// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Property tests for the cache round trip: whatever identity goes in through
//! `upsert` comes back unchanged (aliases deduped by normalised form), both
//! from the in-memory store and across a close and reopen of a file store.

mod common;

use std::sync::atomic::{AtomicU32, Ordering};

use common::seeded_config;
use proptest::prelude::*;
use simbad_resolver::identity::namespace;
use simbad_resolver::normalize::normalize;
use simbad_resolver::{
    AliasKind, Cache, ObjectType, ResolvedAlias, ResolvedIdentity, Store, TargetSource,
    UpsertOutcome,
};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime")
}

/// A database path in the temp dir, unique to this process and call.
fn unique_db_path() -> std::path::PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("simbad-resolver-props-{}-{n}.redb", std::process::id()))
}

fn alias_kind() -> impl Strategy<Value = AliasKind> {
    proptest::sample::select(&[AliasKind::Designation, AliasKind::CommonName, AliasKind::User][..])
}

fn identity() -> impl Strategy<Value = ResolvedIdentity> {
    (
        proptest::option::of(1i64..10_000_000),
        "[A-Z][A-Za-z0-9]{1,8}( [0-9]{1,5})?",
        proptest::option::of("[A-Z][a-z]{2,9} [A-Z][a-z]{2,9}"),
        proptest::sample::select(
            &[ObjectType::Galaxy, ObjectType::OpenCluster, ObjectType::Other][..],
        ),
        (0.0f64..360.0, -90.0f64..=90.0),
        proptest::option::of(-30.0f64..30.0),
        (
            proptest::option::of(0.0f64..1000.0),
            proptest::option::of(0.0f64..1000.0),
            proptest::option::of(any::<i16>()),
        ),
        proptest::collection::vec(("[A-Z][A-Za-z0-9 ]{1,10}", alias_kind()), 0..5),
        proptest::sample::select(&[TargetSource::Seed, TargetSource::Resolved][..]),
    )
        .prop_map(
            |(oid, designation, common, object_type, (ra, dec), v_mag, galdim, aliases, source)| {
                ResolvedIdentity {
                    simbad_oid: oid,
                    primary_designation: designation,
                    common_name: common,
                    object_type,
                    otype_raw: "G".to_owned(),
                    ra_deg: ra,
                    dec_deg: dec,
                    v_mag,
                    galdim_majaxis_arcmin: galdim.0,
                    galdim_minaxis_arcmin: galdim.1,
                    galdim_angle_deg: galdim.2,
                    aliases: aliases.into_iter().map(|(a, k)| ResolvedAlias::new(a, k)).collect(),
                    source,
                }
            },
        )
}

/// The store keeps floats as JSON, whose default parser can be one unit in the
/// last place off, so compare with a relative tolerance far below any
/// astrometric meaning.
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-12 * a.abs().max(b.abs()).max(1.0)
}

fn close_opt(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => close(a, b),
        (None, None) => true,
        _ => false,
    }
}

/// Asserts `stored` is `input` as the cache promises to keep it.
fn assert_round_trip(input: &ResolvedIdentity, stored: &simbad_resolver::CachedTarget) {
    let back = stored.to_identity();
    assert_eq!(back.simbad_oid, input.simbad_oid);
    assert_eq!(back.primary_designation, input.primary_designation);
    assert_eq!(back.common_name, input.common_name);
    assert_eq!(back.object_type, input.object_type);
    assert_eq!(back.otype_raw, input.otype_raw);
    assert!(close(back.ra_deg, input.ra_deg), "ra {} vs {}", back.ra_deg, input.ra_deg);
    assert!(close(back.dec_deg, input.dec_deg), "dec {} vs {}", back.dec_deg, input.dec_deg);
    assert!(close_opt(back.v_mag, input.v_mag));
    assert!(close_opt(back.galdim_majaxis_arcmin, input.galdim_majaxis_arcmin));
    assert!(close_opt(back.galdim_minaxis_arcmin, input.galdim_minaxis_arcmin));
    assert_eq!(back.galdim_angle_deg, input.galdim_angle_deg);
    assert_eq!(back.source, input.source);

    let mut normalized: Vec<&str> = stored.aliases.iter().map(|a| a.normalized.as_str()).collect();
    let stored_count = normalized.len();
    normalized.sort_unstable();
    normalized.dedup();
    assert_eq!(normalized.len(), stored_count, "aliases are unique by normalised form");
    let primary = normalize(&input.primary_designation);
    for wanted in input.aliases.iter().map(|a| a.normalized.as_str()).chain([primary.as_str()]) {
        assert!(normalized.contains(&wanted), "alias {wanted:?} lost: {normalized:?}");
    }
}

proptest! {
    #![proptest_config(seeded_config(16))]

    /// In-memory: `upsert` reports `Inserted`, and `get_by_id`,
    /// `get_by_normalized` and `get_by_simbad_oid` all return the same target.
    #[test]
    fn upsert_then_read_returns_the_same_identity(input in identity()) {
        runtime().block_on(async {
            let store = Store::in_memory().unwrap();
            let cache = store.cache();
            let (id, outcome) = cache.upsert(&input, &namespace("props.cache")).await.unwrap();
            assert_eq!(outcome, UpsertOutcome::Inserted);

            let by_id = cache.get_by_id(id).await.unwrap().expect("stored target");
            assert_round_trip(&input, &by_id);
            let by_alias = cache
                .get_by_normalized(&normalize(&input.primary_designation))
                .await
                .unwrap()
                .expect("primary designation is searchable");
            assert_eq!(by_alias.id, id);
            if let Some(oid) = input.simbad_oid {
                let by_oid = cache.get_by_simbad_oid(oid).await.unwrap().expect("by oid");
                assert_eq!(by_oid.id, id);
            }
        });
    }
}

proptest! {
    #![proptest_config(seeded_config(8))]

    /// File-backed: the identity survives dropping the store and reopening
    /// the same file.
    #[test]
    fn identity_survives_close_and_reopen(input in identity()) {
        let path = unique_db_path();
        runtime().block_on(async {
            let id = {
                let store = Store::open(&path).unwrap();
                store.cache().upsert(&input, &namespace("props.cache")).await.unwrap().0
            };
            let reopened = Store::open(&path).unwrap();
            let stored = reopened.cache().get_by_id(id).await.unwrap().expect("persisted target");
            assert_round_trip(&input, &stored);
        });
        let _ = std::fs::remove_file(&path);
    }
}
