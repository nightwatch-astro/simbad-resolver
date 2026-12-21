// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Query normalization pipeline.
//!
//! The pipeline applied by [`normalize`]:
//!
//! 1. NFKC Unicode normalization (compatibility decomposition, canonical
//!    composition) — collapses lookalike characters.
//! 2. Casefold to ASCII lowercase for letter characters.
//! 3. Strip all punctuation characters **except** digits and letters.
//! 4. Collapse runs of internal whitespace to a single space.
//! 5. Trim leading/trailing whitespace.
//! 6. Expand catalog-prefix shorthands:
//!    - `m<digits>` → `m <digits>` (Messier)
//!    - `ngc<digits>` → `ngc <digits>`
//!    - `ic<digits>` → `ic <digits>`
//!    - `sh2<digits>` → `sh2 <digits>` (Sharpless)
//!    - `b<digits>` → `b <digits>` (Barnard)
//!    - `vdb<digits>` → `vdb <digits>`
//!    - `ldn<digits>` → `ldn <digits>`
//!    - `lbn<digits>` → `lbn <digits>`
//!    - `mel<digits>` → `mel <digits>` (Melotte)
//!    - `c<digits>` → `c <digits>` (Caldwell)
//!    - `arp<digits>` → `arp <digits>`

use unicode_normalization::UnicodeNormalization;

/// Normalize a free-form query string for catalog lookup.
///
/// The output is a lowercased, whitespace-collapsed, punctuation-stripped,
/// prefix-expanded string suitable for exact-match hashing and token-set
/// similarity scoring.
///
/// ```
/// use simbad_resolver::normalize::normalize;
///
/// assert_eq!(normalize("M31"), "m 31"); // catalog-prefix expansion
/// assert_eq!(normalize("NGC-5457"), "ngc 5457"); // punctuation stripped
/// assert_eq!(normalize("  M  31  "), "m 31"); // whitespace collapsed + trimmed
/// ```
#[must_use]
pub fn normalize(input: &str) -> String {
    normalize_with(input, default_table())
}

/// The built-in table, built once so plain `normalize` does not allocate it per call.
fn default_table() -> &'static PrefixTable {
    static TABLE: std::sync::LazyLock<PrefixTable> = std::sync::LazyLock::new(PrefixTable::default);
    &TABLE
}

/// Like [`normalize`], but expands the prefixes in `table`.
///
/// With [`PrefixTable::default`] the output is identical to [`normalize`].
#[must_use]
pub fn normalize_with(input: &str, table: &PrefixTable) -> String {
    // Stage 1a: NFKC normalization.
    let nfkc: String = input.nfkc().collect();

    // Stage 1b: casefold to ASCII lowercase (astronomy names are ASCII).
    let lower = nfkc.to_lowercase();

    // Stage 1c: strip punctuation (keep letters, digits, whitespace).
    let stripped: String = lower
        .chars()
        .map(|c| if c.is_alphanumeric() || c.is_whitespace() { c } else { ' ' })
        .collect();

    // Stage 1d: collapse whitespace and trim.
    let collapsed = collapse_spaces(&stripped);

    // Stage 1e: prefix expansion.
    expand_prefixes(&collapsed, table)
}

/// Collapse runs of whitespace to a single space and trim edges.
fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true; // treat start as space to skip leading spaces
    for c in s.chars() {
        if c.is_whitespace() {
            if !prev_space {
                out.push(' ');
            }
            prev_space = true;
        } else {
            out.push(c);
            prev_space = false;
        }
    }
    // Trim trailing space added above.
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Default catalog prefixes, ordered from longest to shortest.
const DEFAULT_PREFIXES: &[&str] = &[
    "sharpless",
    "caldwell",
    "barnard",
    "melotte",
    "openngc",
    "abell",
    "ngc",
    "lbn",
    "ldn",
    "vdb",
    "sh2",
    "mel",
    "arp",
    "ic",
    "m",
    "b",
    "c",
];

/// Catalog prefixes that [`normalize_with`] expands (`m31` → `m 31`).
///
/// [`PrefixTable::default`] holds the built-in list used by [`normalize`].
/// Callers register extra prefixes with [`PrefixTable::with_prefix`]. Matching
/// is longest-prefix-first, so a registered `"sh2"` wins over `"s"`.
///
/// ```
/// use simbad_resolver::normalize::{normalize_with, PrefixTable};
///
/// let table = PrefixTable::default().with_prefix("hd");
/// assert_eq!(normalize_with("HD209458", &table), "hd 209458");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefixTable {
    prefixes: Vec<String>,
}

impl Default for PrefixTable {
    fn default() -> Self {
        Self { prefixes: DEFAULT_PREFIXES.iter().map(|p| (*p).to_owned()).collect() }
    }
}

impl PrefixTable {
    /// A table with no prefixes (nothing is expanded).
    #[must_use]
    pub const fn empty() -> Self {
        Self { prefixes: Vec::new() }
    }

    /// Register an extra prefix. It is lowercased; empty or duplicate
    /// prefixes are ignored.
    #[must_use]
    pub fn with_prefix(mut self, prefix: &str) -> Self {
        let p = prefix.trim().to_lowercase();
        if !p.is_empty() && !self.prefixes.contains(&p) {
            self.prefixes.push(p);
            // Stable sort keeps registration order among equal lengths.
            self.prefixes.sort_by_key(|x| std::cmp::Reverse(x.len()));
        }
        self
    }

    /// The registered prefixes, longest first.
    #[must_use]
    pub fn prefixes(&self) -> &[String] {
        &self.prefixes
    }
}

/// Expand catalog prefix shorthands so `m31` becomes `m 31` etc.
///
/// The pattern is: a known prefix immediately followed by a digit, with no
/// space in between. We insert a single space. If a space already separates
/// the prefix from the number, the result is unchanged.
fn expand_prefixes(s: &str, table: &PrefixTable) -> String {
    for prefix in &table.prefixes {
        if let Some(rest) = s.strip_prefix(prefix.as_str()) {
            // `rest` must start with a digit for this to be a valid prefix expansion.
            if rest.starts_with(|c: char| c.is_ascii_digit()) {
                return format!("{prefix} {rest}");
            }
        }
    }
    s.to_owned()
}

/// Tokenize a normalized string into a sorted, deduplicated set of tokens.
///
/// ```
/// use simbad_resolver::normalize::{normalize, tokenize};
///
/// let normalized = normalize("NGC 5457");
/// assert_eq!(tokenize(&normalized), vec!["5457", "ngc"]);
/// ```
#[must_use]
pub fn tokenize(normalized: &str) -> Vec<&str> {
    let mut tokens: Vec<&str> = normalized.split_whitespace().collect();
    tokens.sort_unstable();
    tokens.dedup();
    tokens
}

/// Token-set (Jaccard) similarity between two free-form names, in `0.0..=1.0`.
///
/// Both inputs pass through [`normalize`] (so `M31` ≈ `M 31`) and are split into
/// token **sets**; the score is `|A ∩ B| / |A ∪ B|`. This rewards reordered,
/// partial, and extra-word matches — `"galaxy andromeda"` vs `"Andromeda Galaxy"`
/// scores `1.0`, `"Andromeda"` vs `"Andromeda Galaxy"` scores `0.5`. Being
/// token-granular, it does **not** see intra-token typos: `"andromda"` scores
/// `0.0` against `"andromeda"`. Two empty inputs score `0.0`.
///
/// This is what backs the fuzzy tier of [`crate::SimbadResolver::search`] via
/// [`crate::ResolverConfig::with_fuzzy`].
///
/// ```
/// use simbad_resolver::normalize::token_set_similarity;
///
/// let s = token_set_similarity("galaxy andromeda", "Andromeda Galaxy");
/// assert!((s - 1.0).abs() < f32::EPSILON, "reordered tokens still match fully");
///
/// let partial = token_set_similarity("Andromeda", "Andromeda Galaxy");
/// assert!((partial - 0.5).abs() < f32::EPSILON, "1 shared / 2 union tokens");
/// ```
#[must_use]
pub fn token_set_similarity(a: &str, b: &str) -> f32 {
    jaccard_normalized(&normalize(a), &normalize(b))
}

/// Jaccard overlap of the whitespace token sets of two already-[`normalize`]d
/// strings. Callers holding a precomputed normalized form (e.g. a stored alias)
/// use this to avoid renormalizing on every comparison.
#[must_use]
#[allow(clippy::cast_precision_loss)] // token counts are tiny; the ratio is exact in f32
pub(crate) fn jaccard_normalized(a_norm: &str, b_norm: &str) -> f32 {
    use std::collections::HashSet;
    let a: HashSet<&str> = a_norm.split_whitespace().collect();
    let b: HashSet<&str> = b_norm.split_whitespace().collect();
    let intersection = a.intersection(&b).count();
    let union = a.len() + b.len() - intersection;
    if union == 0 {
        0.0
    } else {
        intersection as f32 / union as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `normalize` must reuse one built table; a per-call (leaked) table fails.
    #[test]
    fn normalize_reuses_one_static_default_table() {
        assert!(std::ptr::eq(default_table(), default_table()));
    }

    #[test]
    fn custom_prefix_expands_and_default_does_not() {
        let t = PrefixTable::default().with_prefix("HD").with_prefix("hd");
        assert_eq!(normalize_with("HD209458", &t), "hd 209458");
        assert_eq!(normalize("HD209458"), "hd209458");
        assert_eq!(t.prefixes().iter().filter(|p| *p == "hd").count(), 1);
    }

    #[test]
    fn longest_prefix_wins_and_empty_table_is_inert() {
        let t = PrefixTable::default().with_prefix("m").with_prefix("m1");
        assert_eq!(normalize_with("m12", &t), "m1 2");
        let t = PrefixTable::default().with_prefix("mx");
        assert_eq!(normalize_with("mx5", &t), "mx 5");
        assert_eq!(normalize_with("m31", &PrefixTable::empty()), "m31");
    }

    /// Input → expected output, one row per class: casefold, punctuation,
    /// whitespace, every built-in catalog prefix, bare prefix (no digit),
    /// already-spaced, plain words, and empty.
    #[test]
    fn normalize_known_answers() {
        let cases = [
            ("M31", "m 31"),
            ("m101", "m 101"),
            ("NGC224", "ngc 224"),
            ("IC1396", "ic 1396"),
            ("Sh2-155", "sh2 155"),
            ("NGC-5457", "ngc 5457"),
            ("m  101", "m 101"),
            ("  M31  ", "m 31"),
            ("B33", "b 33"),
            ("C14", "c 14"),
            ("Arp273", "arp 273"),
            ("vdB1", "vdb 1"),
            ("LDN1250", "ldn 1250"),
            ("LBN500", "lbn 500"),
            ("Mel15", "mel 15"),
            ("Abell2151", "abell 2151"),
            ("Barnard33", "barnard 33"),
            ("Sharpless155", "sharpless 155"),
            ("Melotte15", "melotte 15"),
            ("Caldwell14", "caldwell 14"),
            ("OpenNGC42", "openngc 42"),
            // A bare prefix with no following digit must not gain a space.
            ("M", "m"),
            ("IC", "ic"),
            ("Barnard", "barnard"),
            ("Mel", "mel"),
            ("NGC 224", "ngc 224"),
            ("Andromeda Galaxy", "andromeda galaxy"),
            ("M101 LRGB", "m 101 lrgb"),
            ("Light", "light"),
            ("", ""),
        ];
        for (input, expected) in cases {
            assert_eq!(normalize(input), expected, "normalize({input:?})");
        }
    }

    /// Scores for the classes the doctests do not cover: catalog expansion
    /// before tokenising, disjoint names, the documented token-granularity
    /// limit, and empty inputs.
    #[test]
    fn similarity_known_answers() {
        let cases = [
            // "m31" -> {m, 31}; "M 31 Galaxy" -> {m, 31, galaxy}: 2 shared / 3 union.
            ("m31", "M 31 Galaxy", 2.0_f32 / 3.0),
            ("Orion Nebula", "Andromeda Galaxy", 0.0),
            // A one-character typo shares no whole token (documented limitation).
            ("andromda", "andromeda", 0.0),
            ("", "andromeda", 0.0),
            ("", "", 0.0),
        ];
        for (a, b, expected) in cases {
            let got = token_set_similarity(a, b);
            assert!((got - expected).abs() < 1e-6, "similarity({a:?}, {b:?}) = {got}");
        }
    }
}
