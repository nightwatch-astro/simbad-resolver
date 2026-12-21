// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bolero harnesses for the pure parsers: name normalisation, token sets, the
//! TSV wire helpers, and the Caldwell lookup.
//!
//! Under `cargo test`/`cargo nextest` each harness replays only the committed
//! corpus in `tests/__fuzz__/<harness>/corpus`, so a PR run is deterministic.
//! Random exploration is opt-in: set `BOLERO_RANDOM_ITERATIONS=<n>` (the stress
//! profile) or run `cargo bolero test <name>`. The corpus files are fixed
//! pseudo-random bytes; every typed harness maps any bytes onto inputs that
//! reach its success path (a designation, a whitespace-delimited line, a TSV row),
//! so a constant-returning mutant fails the replay.
//!
//! Invariants: nothing panics on arbitrary text; `normalize` output is
//! canonical and keeps every ASCII digit; a name is fully similar to itself;
//! a structured row (typed numbers rendered to TSV) is accepted exactly when
//! its coordinates are in range, and then carries every field back unchanged;
//! every mapped Caldwell number has a designation.

use simbad_resolver::caldwell::{caldwell_to_designation, parse_caldwell_number};
use simbad_resolver::normalize::{normalize, token_set_similarity, tokenize};
use simbad_resolver::wire::{
    collapse_spaces, parse_basic_row, parse_optional_i16, parse_optional_mag, unquote,
};

/// Zero random iterations: PR runs replay the committed corpus only. The
/// `BOLERO_RANDOM_ITERATIONS` environment variable overrides it for stress runs.
const REPLAY_ONLY: usize = 0;

/// A catalog prefix, a separator and a number rendered into one designation
/// (`NGC\t224`, `M31`, ...) always normalizes to `<prefix> <number>`, so a
/// constant-returning `normalize` fails on every input. The trailing strings
/// exercise the remaining invariants on arbitrary text.
#[test]
fn fuzz_normalize_and_tokens() {
    const PREFIXES: [&str; 3] = ["M", "NGC", "IC"];
    const SEPARATORS: [&str; 4] = ["", " ", "  ", "\t"];
    bolero::check!()
        .with_type::<(u16, u8, u8, u8, String, String)>()
        .with_iterations(REPLAY_ONLY)
        .for_each(|(number, prefix_pick, separator_pick, pad_pick, a, b)| {
            let prefix = PREFIXES[usize::from(*prefix_pick) % PREFIXES.len()];
            let separator = SEPARATORS[usize::from(*separator_pick) % SEPARATORS.len()];
            let pad = SEPARATORS[usize::from(*pad_pick) % SEPARATORS.len()];
            let designation = format!("{pad}{prefix}{separator}{number}{pad}");
            let expected = format!("{} {number}", prefix.to_lowercase());
            assert_eq!(normalize(&designation), expected, "{designation:?}");
            assert_eq!(tokenize(&expected).len(), 2);
            assert!(tokenize(&expected).contains(&number.to_string().as_str()));
            let compact = format!("{prefix}{number}");
            assert!((token_set_similarity(&designation, &compact) - 1.0).abs() < f32::EPSILON);

            let out = normalize(a);
            assert_eq!(out.trim(), out.as_str());
            assert!(!out.contains("  "));
            assert!(out.chars().all(|c| c == ' ' || c.is_alphanumeric()));
            // ASCII digits survive normalisation (it may only add digits, via NFKC).
            let digits = |text: &str| text.chars().filter(char::is_ascii_digit).count();
            assert!(digits(&out) >= digits(a), "{a:?} -> {out:?}");
            assert_eq!(normalize(&out), out, "normalize is idempotent");
            let tokens = tokenize(&out);
            assert!(tokens.windows(2).all(|w| w[0] < w[1]));
            assert_eq!(tokens.is_empty(), out.is_empty());
            let score = token_set_similarity(a, b);
            assert!((0.0..=1.0).contains(&score));
            assert!((score - token_set_similarity(b, a)).abs() < f32::EPSILON);
            let self_score = token_set_similarity(a, a);
            let expected_self = if tokens.is_empty() { 0.0 } else { 1.0 };
            assert!((self_score - expected_self).abs() < f32::EPSILON, "{a:?}: {self_score}");
        });
}

/// Three known words joined by whitespace runs (spaces and tabs, with leading
/// and trailing runs) collapse to the words joined by single spaces, so a
/// constant-returning `collapse_spaces` fails. Typed numbers rendered to text
/// check that the optional parsers recover the value, and `Cn` / `Caldwell n`
/// parse back to `n`. The trailing string checks the same helpers never panic
/// on arbitrary text.
#[test]
fn fuzz_wire_helpers() {
    const RUNS: [&str; 4] = [" ", "\t", "  ", " \t "];
    bolero::check!()
        .with_type::<(u16, u16, u16, u8, u8, u8, u8, i16, u32, String)>()
        .with_iterations(REPLAY_ONLY)
        .for_each(|(w1, w2, w3, lead, mid, tail, _, angle, mag_raw, text)| {
            let run = |pick: &u8| RUNS[usize::from(*pick) % RUNS.len()];
            let line =
                format!("{}w{w1}{}w{w2}{}w{w3}{}", run(lead), run(mid), run(tail), run(lead));
            let expected = format!("w{w1} w{w2} w{w3}");
            assert_eq!(collapse_spaces(&line), expected, "{line:?}");
            assert_eq!(unquote(&format!("\"{expected}\"")), expected);

            let mag = f64::from(mag_raw % 1_000_000) / 1000.0;
            assert_eq!(parse_optional_mag(&mag.to_string()), Some(mag));
            assert_eq!(parse_optional_mag(""), None);
            assert_eq!(parse_optional_i16(&angle.to_string()), Some(*angle));
            assert_eq!(parse_optional_i16(""), None);
            assert_eq!(parse_caldwell_number(&format!("C{w1}")), Some(*w1));
            assert_eq!(parse_caldwell_number(&format!("Caldwell {w2}")), Some(*w2));

            let collapsed = collapse_spaces(text);
            assert_eq!(collapse_spaces(&collapsed), collapsed);
            let _ = unquote(text);
            let _ = parse_optional_mag(text);
            let _ = parse_optional_i16(text);
            let _ = parse_caldwell_number(text);
            if let Some((_, _, ra, dec, ..)) = parse_basic_row(text) {
                assert!((0.0..360.0).contains(&ra) && (-90.0..=90.0).contains(&dec));
            }
        });
}

/// Typed fields rendered to a TSV line reach the success path of
/// `parse_basic_row` for any bytes: ra spans -10..370 and dec -100..100, so
/// most rows are in range and some are not. It must accept a row exactly when
/// ra and dec are in range, and then return each field unchanged.
#[test]
fn fuzz_basic_row_from_typed_fields() {
    bolero::check!()
        .with_type::<(i64, u32, u32, Option<u32>, Option<u32>, Option<u32>, Option<i16>)>()
        .with_iterations(REPLAY_ONLY)
        .for_each(|&(oid, ra_raw, dec_raw, v_raw, major_raw, minor_raw, angle)| {
            let ra = f64::from(ra_raw % 380_000) / 1000.0 - 10.0;
            let dec = f64::from(dec_raw % 200_000) / 1000.0 - 100.0;
            let milli = |raw: Option<u32>| raw.map(|x| f64::from(x % 1_000_000) / 1000.0);
            let (v, major, minor) = (milli(v_raw), milli(major_raw), milli(minor_raw));
            let render = |value: Option<f64>| value.map(|x| x.to_string()).unwrap_or_default();
            let line = format!(
                "{oid}\t\"M  31\"\t{ra}\t{dec}\t\"G\"\t{}\t{}\t{}\t{}",
                render(v),
                render(major),
                render(minor),
                angle.map(|x| x.to_string()).unwrap_or_default()
            );
            let in_range = (0.0..360.0).contains(&ra) && (-90.0..=90.0).contains(&dec);
            let parsed = parse_basic_row(&line);
            assert_eq!(parsed.is_some(), in_range, "{line:?}");
            if let Some(row) = parsed {
                assert_eq!(
                    row,
                    (oid, "M  31".to_owned(), ra, dec, "G".to_owned(), v, major, minor, angle),
                    "{line:?}"
                );
            }
        });
}

/// `C1..=C109` all map to a designation except C99 (the Coalsack has none);
/// everything else, including `0`, maps to `None`. Raw bytes are folded into
/// `0..=127` so most inputs land in the mapped range.
#[test]
fn fuzz_caldwell_lookup() {
    bolero::check!().with_type::<u8>().with_iterations(REPLAY_ONLY).for_each(|&raw| {
        let n = u16::from(raw % 128);
        let designation = caldwell_to_designation(n);
        if (1..=109).contains(&n) && n != 99 {
            let designation = designation.expect("mapped Caldwell number has a designation");
            assert!(!designation.is_empty(), "C{n}");
            assert_eq!(parse_caldwell_number(&format!("C{n}")), Some(n));
            assert_eq!(parse_caldwell_number(&format!("Caldwell {n}")), Some(n));
        } else {
            assert_eq!(designation, None, "C{n}");
        }
    });
}
