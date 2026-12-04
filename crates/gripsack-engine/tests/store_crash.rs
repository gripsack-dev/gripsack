//! Spec: docs/spec/store.md
//!
//! A fetch killed or powered off after any of its effects.

mod support;

use gripsack_engine::port::{CrashKinds, MemFs, MemNet, PendingBound, explore};
use gripsack_engine::store::{Sha256, StoreError};
use std::io;
use support::{Item, URL, complete, fetch_in, finished, home, objects};

fn fetched(fs: &MemFs, net: &MemNet, body: &[u8], tree: Option<&Sha256>) -> io::Result<Sha256> {
    let run = || fetch_in(fs, net, &home(fs)?, &support::request(body), tree);
    run().map_err(|error| match error {
        StoreError::Io(error) => error,
        other => io::Error::other(other),
    })
}

/// Explore one fetch from an empty filesystem, the state directory's
/// creation included. Whatever the crash: the store holds no object or a
/// complete one, and the next fetch ends with the one object, sealed.
fn explored(body: &[u8], known: bool, kinds: CrashKinds) {
    let net = MemNet::new().serve(URL, body);
    let clean = MemFs::new();
    let digest = fetched(&clean, &net, body, None).unwrap();
    let tree = known.then_some(&digest);
    let exploration = explore(
        &MemFs::new(),
        kinds,
        PendingBound(14),
        |fs| fetched(fs, &net, body, tree).map(drop),
        |fs, point| {
            complete(&fs)?;
            if point.completed && objects(&fs) != [digest.to_string()] {
                return Err("the fetch returned and its object is not durable".into());
            }
            let again = fetched(&fs, &net, body, tree).map_err(|error| error.to_string())?;
            if again != digest || objects(&fs) != [digest.to_string()] {
                return Err(format!("the next fetch gave {again}: {:?}", objects(&fs)));
            }
            finished(&fs)
        },
    )
    .unwrap_or_else(|violation| panic!("{violation}"));
    assert!(exploration.cuts > 20, "{exploration:?}");
}

// claim: STORE-5
#[test]
fn every_cut() {
    // Killed: a tree with every kind of entry, with and without the lock's
    // tree digest.
    let tool = support::tarball(&[
        Item::Dir("empty", 0o700),
        Item::File("bin/tool", b"\x7fELF tool", 0o4755),
        Item::Link("bin/t", "tool"),
        Item::File("share/doc/README", b"read me\n", 0o600),
    ]);
    explored(&tool, true, CrashKinds::Kill);
    explored(&tool, false, CrashKinds::Kill);
    // Powered off: every subset of what was not yet synced is lost.
    let small = support::tarball(&[
        Item::File("bin/tool", b"\x7fELF tool", 0o755),
        Item::Link("t", "bin/tool"),
    ]);
    explored(&small, true, CrashKinds::Both);
    explored(b"#!/bin/sh\necho bare\n", false, CrashKinds::Both);
}
