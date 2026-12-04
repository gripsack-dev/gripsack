//! Spec: docs/spec/architecture.md
//!
//! One suite per port, run against the fake and the real adapter: the
//! semantics of every operation must agree, or a driver tested against the
//! fakes would be tested against a different world. The runs against the
//! fakes are in `gripsack-engine`.

use gripsack_engine::port::conformance;
use gripsack_host::clock::MonotonicClock;
use gripsack_host::fs::RealFs;
use gripsack_host::locks::FlockLocks;
use gripsack_host::net::spool::TempSpool;

#[test]
fn real_fs_meets_the_suite() {
    let home = tempfile::tempdir().unwrap();
    conformance::fs(&RealFs::new(home.path()));
}

#[test]
fn monotonic_clock_meets_the_suite() {
    conformance::clock(&MonotonicClock::start());
}

#[test]
fn host_facts_meet_the_suite() {
    let _alone = SPAWNING.lock().unwrap();
    conformance::host(&gripsack_host::host::host_facts());
}

/// A child between `fork` and `exec` holds a copy of every descriptor of
/// this process, a lock's included, so the lock suite does not run while
/// another test of this binary spawns.
static SPAWNING: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn flock_locks_meet_the_suite() {
    let _alone = SPAWNING.lock().unwrap();
    let home = tempfile::tempdir().unwrap();
    conformance::locks(&FlockLocks::new(home.path().join("locks")));
}

#[test]
fn real_spawn_meets_the_suite() {
    let _alone = SPAWNING.lock().unwrap();
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().canonicalize().unwrap();
    conformance::spawn(&gripsack_host::proc::RealSpawn::default(), &dir);
}

#[test]
fn temp_spool_meets_the_suite() {
    conformance::spool(&TempSpool);
}

/// The same cases on tmpfs, where the image provides one at `/dev/shm`.
#[test]
fn real_fs_meets_the_suite_on_tmpfs() {
    const TMPFS_MAGIC: u64 = 0x0102_1994;
    let shm = std::path::Path::new("/dev/shm");
    let tmpfs = rustix::fs::statfs(shm).is_ok_and(|stat| stat.f_type as u64 == TMPFS_MAGIC);
    if !tmpfs {
        eprintln!("skipped: /dev/shm is not a tmpfs here");
        return;
    }
    let home = tempfile::tempdir_in(shm).unwrap();
    conformance::fs(&RealFs::new(home.path()));
}
