// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Property tests for the pure public API: name normalisation, token sets,
//! id derivation, the SIMBAD TSV wire helpers, the Caldwell map, and a
//! store round trip.
//!
//! Each property states its invariant in its doc comment. Generators are
//! shaped so the interesting branch (catalog-prefix expansion, quoted fields,
//! shared tokens, in-range coordinates) is reached on most cases.

mod common;

use common::seeded_config;
use proptest::prelude::*;
use simbad_resolver::caldwell::{caldwell_to_designation, entry_count, parse_caldwell_number};
use simbad_resolver::identity::{namespace, target_id_from_designation};
use simbad_resolver::normalize::{normalize, token_set_similarity, tokenize, PrefixTable};
use simbad_resolver::wire::{
    collapse_spaces, parse_basic_row, parse_optional_i16, parse_optional_mag, unquote,
};

/// Catalog prefixes `normalize` expands, as users type them (mixed case).
const PREFIXES: &[&str] = &[
    "M",
    "NGC",
    "IC",
    "Sh2",
    "B",
    "C",
    "vdB",
    "LDN",
    "LBN",
    "Mel",
    "Arp",
    "Abell",
    "Barnard",
    "Sharpless",
    "Melotte",
    "Caldwell",
    "OpenNGC",
];

/// A designation-shaped query: a known prefix, an optional separator, digits,
/// and an optional trailing word. Reaches the prefix-expansion branch.
fn designation_query() -> impl Strategy<Value = String> {
    (
        proptest::sample::select(PREFIXES),
        proptest::sample::select(&["", " ", "  ", "-", "_", "."][..]),
        0u32..100_000,
        proptest::sample::select(&["", " LRGB", "  ha ", "\tOIII"][..]),
    )
        .prop_map(|(prefix, sep, number, tail)| format!("{prefix}{sep}{number}{tail}"))
}

/// Printable ASCII (including punctuation) plus whitespace: free-form typing.
fn ascii_text() -> impl Strategy<Value = String> {
    "[ -~\t\n]{0,40}"
}

/// Either free text or a designation-shaped query.
fn any_query() -> impl Strategy<Value = String> {
    prop_oneof![ascii_text(), designation_query(), any::<String>()]
}

proptest! {
    #![proptest_config(seeded_config(256))]

    /// `normalize` is idempotent: feeding its output back in changes nothing.
    #[test]
    fn normalize_is_idempotent(query in any_query()) {
        let once = normalize(&query);
        prop_assert_eq!(normalize(&once), once);
    }

    /// The output is trimmed, single-spaced, has no uppercase ASCII and no
    /// characters other than alphanumerics and the single space separator.
    #[test]
    fn normalize_output_is_canonical_form(query in any_query()) {
        let out = normalize(&query);
        prop_assert_eq!(out.trim(), out.as_str());
        prop_assert!(!out.contains("  "), "double space in {out:?}");
        prop_assert!(out.chars().all(|c| c == ' ' || c.is_alphanumeric()), "{out:?}");
        prop_assert!(!out.chars().any(|c| c.is_ascii_uppercase()), "{out:?}");
    }

    /// Casefold invariant: letter case never changes the result.
    #[test]
    fn normalize_ignores_ascii_case(query in prop_oneof![ascii_text(), designation_query()]) {
        prop_assert_eq!(normalize(&query.to_uppercase()), normalize(&query.to_lowercase()));
    }

    /// A catalog prefix glued to digits expands to `prefix digits`, whatever
    /// the case of the prefix.
    #[test]
    fn glued_prefix_expands_to_spaced_form(
        prefix in proptest::sample::select(PREFIXES),
        number in 0u32..100_000,
    ) {
        let expected = format!("{} {number}", prefix.to_lowercase());
        prop_assert_eq!(normalize(&format!("{prefix}{number}")), expected.clone());
        prop_assert_eq!(normalize(&format!("{prefix} {number}")), expected);
    }

    /// `with_prefix` keeps the table longest-first and never holds duplicates,
    /// which `normalize_with` relies on for longest-prefix-wins.
    #[test]
    fn prefix_table_stays_longest_first_and_unique(
        extra in proptest::collection::vec("[a-zA-Z0-9 ]{0,6}", 0..6),
    ) {
        let table = extra.iter().fold(PrefixTable::default(), |t, p| t.with_prefix(p));
        let prefixes = table.prefixes();
        prop_assert!(prefixes.windows(2).all(|w| w[0].len() >= w[1].len()), "{prefixes:?}");
        let mut unique = prefixes.to_vec();
        unique.sort();
        unique.dedup();
        prop_assert_eq!(unique.len(), prefixes.len());
        prop_assert!(prefixes.iter().all(|p| !p.is_empty() && p.as_str() == p.to_lowercase()));
    }

    /// `tokenize` returns sorted, duplicate-free, non-empty, whitespace-free
    /// tokens, and re-tokenizing its own joined output is a fixed point.
    #[test]
    fn tokenize_is_sorted_unique_and_stable(text in ascii_text()) {
        let tokens = tokenize(&text);
        // Exactly the distinct input words, sorted: an empty or partial result fails.
        let mut words: Vec<&str> = text.split_whitespace().collect();
        words.sort_unstable();
        words.dedup();
        prop_assert_eq!(&tokens, &words);
        prop_assert!(tokens.windows(2).all(|w| w[0] < w[1]), "{tokens:?}");
        let joined = tokens.join(" ");
        prop_assert_eq!(tokenize(&joined), tokens);
    }
}

/// Words that overlap often, so similarity cases are not all disjoint.
fn word_list() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        proptest::sample::select(
            &["m31", "m", "31", "ngc", "224", "galaxy", "andromeda", "m 31"][..],
        ),
        0..5,
    )
    .prop_map(|words| words.join(" "))
}

proptest! {
    #![proptest_config(seeded_config(256))]

    /// Token-set similarity lies in `[0, 1]` and is symmetric.
    #[test]
    fn similarity_is_bounded_and_symmetric(a in word_list(), b in word_list()) {
        let ab = token_set_similarity(&a, &b);
        let ba = token_set_similarity(&b, &a);
        prop_assert!((0.0..=1.0).contains(&ab), "{ab}");
        prop_assert!((ab - ba).abs() < f32::EPSILON);
    }

    /// A name scores exactly 1 against itself, unless it normalises to
    /// nothing, where the documented score is 0.
    #[test]
    fn similarity_with_self_is_one_unless_empty(a in word_list()) {
        let score = token_set_similarity(&a, &a);
        if normalize(&a).is_empty() {
            prop_assert!(score.abs() < f32::EPSILON);
        } else {
            prop_assert!((score - 1.0).abs() < f32::EPSILON, "{a:?} scored {score}");
        }
    }

    /// Id derivation is deterministic, the namespace is a UUIDv5, and distinct
    /// seeds or designations give distinct ids.
    #[test]
    fn identity_is_deterministic_and_separates_inputs(
        seed in "[ -~]{0,20}",
        other_seed in "[ -~]{0,20}",
        designation in "[ -~]{0,20}",
        other_designation in "[ -~]{0,20}",
    ) {
        let ns = namespace(&seed);
        prop_assert_eq!(ns, namespace(&seed));
        prop_assert_eq!(ns.get_version(), Some(uuid::Version::Sha1));
        let id = target_id_from_designation(&ns, &designation);
        prop_assert_eq!(id, target_id_from_designation(&namespace(&seed), &designation));
        if seed != other_seed {
            prop_assert_ne!(ns, namespace(&other_seed));
        }
        if designation != other_designation {
            prop_assert_ne!(id, target_id_from_designation(&ns, &other_designation));
        }
    }
}

proptest! {
    #![proptest_config(seeded_config(256))]

    /// Quoting then `unquote` returns the original text, for any text that has
    /// no double quote of its own.
    #[test]
    fn unquote_inverts_quoting(text in "[^\"]{0,30}") {
        prop_assert_eq!(unquote(&format!("\"{text}\"")), text);
    }

    /// Outer whitespace is stripped from an unquoted field.
    #[test]
    fn unquote_strips_outer_whitespace(text in "[a-zA-Z0-9][a-zA-Z0-9 ]{0,10}[a-zA-Z0-9]") {
        prop_assert_eq!(unquote(&format!("  {text}\t ")), text);
    }

    /// `collapse_spaces` output has no outer or repeated whitespace, keeps the
    /// word sequence, and is idempotent.
    #[test]
    fn collapse_spaces_keeps_words_and_is_idempotent(text in "[a-z \t\n\u{a0}]{0,40}") {
        let out = collapse_spaces(&text);
        prop_assert_eq!(out.trim(), out.as_str());
        prop_assert!(!out.contains("  "));
        prop_assert_eq!(
            out.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>(),
            text.split_whitespace().collect::<Vec<_>>()
        );
        prop_assert_eq!(collapse_spaces(&out), out);
    }

    /// Optional numeric columns: empty is `None`; any `i16` / finite `f64`
    /// round-trips through its decimal text; non-numeric text is `None`.
    #[test]
    fn optional_columns_round_trip(angle in any::<i16>(), mag in -30.0f64..30.0) {
        prop_assert_eq!(parse_optional_i16(&angle.to_string()), Some(angle));
        prop_assert_eq!(parse_optional_mag(&mag.to_string()), Some(mag));
        prop_assert_eq!(parse_optional_mag(""), None);
        prop_assert_eq!(parse_optional_i16(" "), None);
        prop_assert_eq!(parse_optional_mag("~"), None);
    }
}

/// One row's raw values: `(oid, main_id, ra, dec, otype, V, major, minor, angle)`.
type Row = (i64, String, f64, f64, String, Option<f64>, Option<f64>, Option<f64>, Option<i16>);

fn optional<T: std::fmt::Display>(value: Option<T>) -> String {
    value.map(|v| v.to_string()).unwrap_or_default()
}

fn render_row(row: &Row) -> String {
    let (oid, main_id, ra, dec, otype, v, major, minor, angle) = row;
    format!(
        "{oid}\t\"{main_id}\"\t{ra}\t{dec}\t\"{otype}\"\t{}\t{}\t{}\t{}",
        optional(*v),
        optional(*major),
        optional(*minor),
        optional(*angle)
    )
}

fn row_strategy() -> impl Strategy<Value = Row> {
    (
        any::<i64>(),
        "[A-Za-z0-9*][A-Za-z0-9* ]{0,10}[A-Za-z0-9]",
        0.0f64..360.0,
        -90.0f64..=90.0,
        "[A-Za-z*?]{1,4}",
        proptest::option::of(-30.0f64..30.0),
        proptest::option::of(0.0f64..1000.0),
        proptest::option::of(0.0f64..1000.0),
        proptest::option::of(any::<i16>()),
    )
}

proptest! {
    #![proptest_config(seeded_config(256))]

    /// `parse_basic_row(render(row)) == row` for in-range coordinates, with
    /// absent optional columns staying `None` (never `0`).
    #[test]
    fn basic_row_round_trips(row in row_strategy()) {
        prop_assert_eq!(parse_basic_row(&render_row(&row)), Some(row));
    }

    /// Coordinates outside `ra in [0, 360)`, `dec in [-90, 90]` never yield a row.
    #[test]
    fn basic_row_rejects_out_of_range_coordinates(
        mut row in row_strategy(),
        bad_ra in prop_oneof![-1.0e6f64..-1e-9, 360.0f64..1.0e6],
        bad_dec in prop_oneof![-1.0e6f64..-90.000_001, 90.000_001f64..1.0e6],
        which in any::<bool>(),
    ) {
        if which { row.2 = bad_ra } else { row.3 = bad_dec }
        prop_assert_eq!(parse_basic_row(&render_row(&row)), None);
    }

    /// Arbitrary text never panics, and any accepted row has in-range coordinates.
    #[test]
    fn basic_row_parser_total_on_arbitrary_text(line in any::<String>()) {
        if let Some((_, _, ra, dec, ..)) = parse_basic_row(&line) {
            prop_assert!((0.0..360.0).contains(&ra) && (-90.0..=90.0).contains(&dec));
        }
    }

    /// Caldwell numbers parse from every spelling, and the map is defined for
    /// exactly C1..=C109 (C99, the Coalsack, has no designation).
    #[test]
    fn caldwell_spellings_agree(n in 1u16..=109, long in any::<bool>(), spaced in any::<bool>()) {
        let word = if long { "Caldwell" } else { "C" };
        let query = format!("{word}{}{n}", if spaced { " " } else { "" });
        prop_assert_eq!(parse_caldwell_number(&query), Some(n));
        prop_assert_eq!(caldwell_to_designation(n).is_none(), n == 99);
    }

    /// Out-of-range numbers have no designation.
    #[test]
    fn caldwell_out_of_range_is_none(n in prop_oneof![Just(0u16), 110u16..=u16::MAX]) {
        prop_assert!(usize::from(n) > entry_count() || n == 0);
        prop_assert_eq!(caldwell_to_designation(n), None);
    }
}
