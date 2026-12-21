// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bolero harnesses for the pure parsers: name normalisation, token sets, the
//! TSV wire helpers, and the Caldwell lookup.
//!
//! Under `cargo test`/`cargo nextest` each harness replays its corpus and runs
//! a bounded number of random inputs. `cargo bolero test <name>` fuzzes it
//! without that bound.
//!
//! Invariants: nothing panics on arbitrary text; `normalize` output is
//! canonical; an accepted TSV row has in-range coordinates; a structured row
//! (typed numbers rendered to TSV) is accepted exactly when its coordinates
//! are in range.

use simbad_resolver::caldwell::{caldwell_to_designation, parse_caldwell_number};
use simbad_resolver::normalize::{normalize, token_set_similarity, tokenize};
use simbad_resolver::wire::{
    collapse_spaces, parse_basic_row, parse_optional_i16, parse_optional_mag, unquote,
};

const ITERATIONS: usize = 300;

#[test]
fn fuzz_normalize_and_tokens() {
    bolero::check!().with_type::<(String, String)>().with_iterations(ITERATIONS).for_each(
        |(a, b)| {
            let out = normalize(a);
            assert_eq!(out.trim(), out.as_str());
            assert!(!out.contains("  "));
            assert!(out.chars().all(|c| c == ' ' || c.is_alphanumeric()));
            let tokens = tokenize(&out);
            assert!(tokens.windows(2).all(|w| w[0] < w[1]));
            let score = token_set_similarity(a, b);
            assert!((0.0..=1.0).contains(&score));
            assert!((score - token_set_similarity(b, a)).abs() < f32::EPSILON);
        },
    );
}

#[test]
fn fuzz_wire_helpers_on_arbitrary_text() {
    bolero::check!().with_type::<String>().with_iterations(ITERATIONS).for_each(|text| {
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
/// `parse_basic_row`; it must accept the row exactly when ra and dec are in range.
#[test]
fn fuzz_basic_row_from_typed_fields() {
    bolero::check!()
        .with_type::<(i64, f64, f64, Option<f64>, Option<f64>, Option<f64>, Option<i16>)>()
        .with_iterations(ITERATIONS)
        .for_each(|&(oid, ra, dec, v, major, minor, angle)| {
            let opt = |value: Option<f64>| value.map(|x| x.to_string()).unwrap_or_default();
            let line = format!(
                "{oid}\t\"M  31\"\t{ra}\t{dec}\t\"G\"\t{}\t{}\t{}\t{}",
                opt(v),
                opt(major),
                opt(minor),
                angle.map(|x| x.to_string()).unwrap_or_default()
            );
            let in_range = (0.0..360.0).contains(&ra) && (-90.0..=90.0).contains(&dec);
            assert_eq!(parse_basic_row(&line).is_some(), in_range, "{line:?}");
        });
}

#[test]
fn fuzz_caldwell_lookup() {
    bolero::check!().with_type::<u16>().with_iterations(ITERATIONS).for_each(|&n| {
        if let Some(designation) = caldwell_to_designation(n) {
            assert!((1..=109).contains(&n));
            assert_ne!(designation, "");
        }
    });
}
