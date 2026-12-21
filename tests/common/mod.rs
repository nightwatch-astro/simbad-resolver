// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Helpers shared by the property-test files.

use proptest::test_runner::{Config, RngSeed};

/// Seed for pull-request runs, so the same cases run every time.
const PR_SEED: u64 = 0x51_4D_BA_D5;

/// A proptest config that runs `cases` cases from a fixed seed. Setting
/// `PROPTEST_RNG_SEED` (stress or exploration runs) overrides the seed.
pub fn seeded_config(cases: u32) -> Config {
    let mut config = Config { cases, ..Config::default() };
    if matches!(config.rng_seed, RngSeed::Random) {
        config.rng_seed = RngSeed::Fixed(PR_SEED);
    }
    config
}
