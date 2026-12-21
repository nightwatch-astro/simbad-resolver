// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Deterministic `UUIDv5` derivation for a resolved target's stable id.
//!
//! The derivation is caller-namespaced rather than using a single fixed seed:
//! this crate is embedded by many consumers, each of which must own its own
//! namespace to avoid id collisions:
//!
//! ```text
//! ns        = UUIDv5(namespace=dns, name=<caller-supplied seed>)
//! target_id = UUIDv5(namespace=ns, name=<designation>)
//! ```
//!
//! This makes the id stable across machines and catalog updates as long as
//! the seed and the canonical designation do not change.

use uuid::Uuid;

/// Derive a namespace UUID from a caller-supplied seed string.
///
/// Callers should pick a fixed, application-specific seed (e.g.
/// `"my-app.targets"`) and reuse it across runs; the namespace — and
/// therefore every id derived from it — is stable for a given seed.
///
/// This is also what [`crate::ResolverConfig::new`] calls internally to
/// derive [`crate::ResolverConfig::namespace`].
///
/// ```
/// use simbad_resolver::identity::namespace;
///
/// let a = namespace("my-app.targets");
/// let b = namespace("my-app.targets");
/// let c = namespace("other-app.targets");
/// assert_eq!(a, b, "same seed derives the same namespace");
/// assert_ne!(a, c, "different seeds derive different namespaces");
/// ```
#[must_use]
pub fn namespace(seed: &str) -> Uuid {
    Uuid::new_v5(&Uuid::NAMESPACE_DNS, seed.as_bytes())
}

/// Derive the deterministic `UUIDv5` target id for a canonical `designation`
/// within namespace `ns`.
///
/// The `designation` should be the precedence-winning canonical designation
/// for the resolved object (dedup by `simbad_oid` when available; this is the
/// fallback key otherwise).
///
/// ```
/// use simbad_resolver::identity::{namespace, target_id_from_designation};
///
/// let ns = namespace("my-app.targets");
/// let id1 = target_id_from_designation(&ns, "M 31");
/// let id2 = target_id_from_designation(&ns, "M 31");
/// let id3 = target_id_from_designation(&ns, "M 101");
/// assert_eq!(id1, id2, "same namespace + designation is deterministic");
/// assert_ne!(id1, id3);
/// ```
#[must_use]
pub fn target_id_from_designation(ns: &Uuid, designation: &str) -> Uuid {
    Uuid::new_v5(ns, designation.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Known-answer vector: persisted target ids are derived from these two
    /// calls, so any change to the seed or designation mapping breaks every
    /// caller's stored ids. The expected values come from an independent
    /// RFC 4122 UUIDv5 implementation (Python `uuid.uuid5`).
    #[test]
    fn seed_pipeline_matches_known_answer_vector() {
        let ns = namespace("astro-plan.targets");
        assert_eq!(ns.to_string(), "b83f6123-043f-569d-bf50-ab3a74c86897");
        assert_eq!(
            target_id_from_designation(&ns, "M 31").to_string(),
            "28dad912-5e8f-52b3-ad71-a708fb4a19df"
        );
    }

    #[test]
    fn different_namespaces_produce_different_ids_for_same_designation() {
        let a = namespace("app-a.targets");
        let b = namespace("app-b.targets");
        assert_ne!(target_id_from_designation(&a, "M 31"), target_id_from_designation(&b, "M 31"));
    }
}
