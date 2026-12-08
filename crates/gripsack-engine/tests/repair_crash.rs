//! Spec: docs/spec/store.md
//! A corrupted but deployed tree must keep its name until a verified tree
//! replaces it. Ordinary recovery and GC can sweep the same sibling names.

mod support;

use gripsack_engine::port::{
    CrashKinds, Fs, FsRead, Locks, MemDir, MemFs, MemLocks, PendingBound, Permissions, explore,
};
use gripsack_engine::store::{Area, Home, Sha256, StoreError, object, tree};
use std::io;
use support::{home, name};

fn candidate(
    fs: &MemFs,
    home: &Home<MemDir>,
    bytes: &[u8],
) -> Result<object::Sealed<MemDir>, StoreError> {
    let staged = object::stage(home, fs)?;
    let mut file = fs.create_file(staged.root(), &name("font"), Permissions::new(0o600))?;
    fs.write(&mut file, bytes)?;
    object::seal(staged, None, home, fs)
}

// A clean initial disk with the wrong bytes durably under the deployed name.
fn initial() -> (MemFs, Sha256, Sha256) {
    let fs = MemFs::new();
    let home = home(&fs).unwrap();
    let clean = candidate(&fs, &home, b"new").unwrap();
    let expected = object::publish(clean, Area::Shared, &home, &fs).unwrap();
    let damaged = candidate(&fs, &home, b"old").unwrap();
    let old = object::publish(damaged, Area::Shared, &home, &fs).unwrap();
    fs.exchange(
        home.store(),
        &old.name().unwrap(),
        home.store(),
        &expected.name().unwrap(),
    )
    .unwrap();
    fs.sync_dir(home.store()).unwrap();
    (fs, expected, old)
}

fn io(error: StoreError) -> io::Error {
    match error {
        StoreError::Io(error) => error,
        other => io::Error::other(other),
    }
}

// claim: STORE-16
#[test]
fn every_repair_cut_keeps_the_deployed_name() {
    let (initial, expected, old) = initial();
    let cuts = explore(
        &initial,
        CrashKinds::Both,
        PendingBound(14),
        |fs| {
            let home = home(fs).map_err(io)?;
            let locks = MemLocks::new();
            let guard = object::repair_guard(&locks)?;
            assert!(
                locks.exclusive(&name("store")).is_err(),
                "GC entered the swap"
            );
            let replacement = candidate(fs, &home, b"new").map_err(io)?;
            assert!(
                guard
                    .replace(expected, Some(replacement), Area::Shared, &home, fs)
                    .map_err(io)?
            );
            object::sweep(&home, fs, &[])
        },
        |fs, point| {
            let check = || -> Result<(), StoreError> {
                let home = home(&fs)?;
                let root = fs.open_dir(home.store(), &expected.name()?)?;
                let digest = tree::digest(&fs, &root)?;
                assert!(digest == expected || (!point.completed && digest == old));
                object::sweep(&home, &fs, &[])?;
                let after = fs.open_dir(home.store(), &expected.name()?)?;
                assert_eq!(
                    tree::digest(&fs, &after)?,
                    digest,
                    "recovery changed the public object"
                );
                Ok(())
            };
            check().map_err(|error| error.to_string())
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(cuts.cuts > 10);
}

#[test]
fn wrong_candidate_cannot_replace_the_corruption() {
    let (fs, expected, old) = initial();
    let home = home(&fs).unwrap();
    let locks = MemLocks::new();
    let guard = object::repair_guard(&locks).unwrap();
    let wrong = candidate(&fs, &home, b"wrong").unwrap();
    assert!(matches!(
        guard.replace(expected, Some(wrong), Area::Shared, &home, &fs),
        Err(StoreError::TreeDigest { .. })
    ));
    assert!(
        !guard
            .replace(expected, None, Area::Shared, &home, &fs)
            .unwrap()
    );
    let root = fs
        .open_dir(home.store(), &expected.name().unwrap())
        .unwrap();
    assert_eq!(tree::digest(&fs, &root).unwrap(), old);
}
