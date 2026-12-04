//! Spec: docs/spec/architecture.md
//!
//! One suite, run against the fake and the real adapter: the volatile
//! semantics of every operation must agree, or `MemFs` explorations would
//! prove things about a different filesystem. The `MemFs` run is in
//! `gripsack-engine`.

use gripsack_engine::port::conformance::suite;
use gripsack_host::fs::RealFs;

#[test]
fn real_fs_meets_the_suite() {
    let home = tempfile::tempdir().unwrap();
    suite(&RealFs::new(home.path()));
}
