//! Spec: docs/spec/store.md
//!
//! A fetch killed or powered off after any of its effects.

mod support;

use gripsack_engine::fetch::parts::PartFetch;
use gripsack_engine::port::{CrashKinds, MemFs, MemNet, PendingBound, explore};
use gripsack_engine::store::{Area, Sha256, StoreError, directory, object};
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

/// Explore one fetch of a tool made of `parts`: whatever the crash, no
/// object or the whole tree, and the next fetch publishes the whole tree.
fn explored_parts(net: &MemNet, parts: &[PartFetch], known: bool, kinds: CrashKinds, bound: usize) {
    let fetched = |fs: &MemFs, tree: Option<&Sha256>| -> io::Result<Sha256> {
        home(fs)
            .and_then(|home| support::parts_in(fs, net, &home, parts, tree))
            .map_err(|error| match error {
                StoreError::Io(error) => error,
                other => io::Error::other(other),
            })
    };
    let digest = fetched(&MemFs::new(), None).unwrap();
    let tree = known.then_some(&digest);
    let exploration = explore(
        &MemFs::new(),
        kinds,
        PendingBound(bound),
        |fs| fetched(fs, tree).map(drop),
        |fs, point| {
            complete(&fs)?;
            let held = objects(&fs);
            if point.completed && held != [digest.to_string()] {
                return Err("the fetch returned and its object is not durable".into());
            }
            if !held.is_empty() && held != [digest.to_string()] {
                return Err(format!("an object that is not the tree: {held:?}"));
            }
            let again = fetched(&fs, tree).map_err(|error| error.to_string())?;
            if again != digest || objects(&fs) != [digest.to_string()] {
                return Err(format!("the next fetch gave {again}: {:?}", objects(&fs)));
            }
            finished(&fs)
        },
    )
    .unwrap_or_else(|violation| panic!("{violation}"));
    assert!(exploration.cuts > 20, "{exploration:?}");
}

// claim: STORE-18
#[test]
fn parts_assembly_crash() {
    // Killed: a bare part and an archive, with and without the lock's tree.
    let net = MemNet::new()
        .serve(support::FONT_URL, support::font())
        .serve(support::PACKAGE_URL, support::package());
    explored_parts(&net, &support::parts(), true, CrashKinds::Kill, 20);
    explored_parts(&net, &support::parts(), false, CrashKinds::Kill, 20);
    // Powered off: one bare part below a directory of its own, every
    // subset of what was not synced lost.
    let a = b"first".to_vec();
    let net = MemNet::new().serve(support::FONT_URL, a.clone());
    let small = [support::part("d/a", support::FONT_URL, &a)];
    explored_parts(&net, &small, true, CrashKinds::Both, 16);
}

/// A tree staged beside `private/` and published as an object of `store/`,
/// as a home file's object is (#769): a rename between two directories,
/// whose two names a power loss may both keep. Whatever is lost, the sweep
/// that recovery runs leaves every object of the store whole.
// claim: STORE-19
#[test]
fn a_tree_staged_beside_another_area_survives_the_sweep() {
    use gripsack_engine::port::{Fs, Name, Permissions};
    use gripsack_engine::store::{Area, object};
    let initial = MemFs::new();
    home(&initial).unwrap();
    let initial = initial.settled();
    let exploration = explore(
        &initial,
        CrashKinds::PowerLoss,
        PendingBound(14),
        |fs| {
            let home = home(fs).map_err(store_io)?;
            let staged = object::stage_beside(&home, Area::Private, fs)?;
            let mut file =
                fs.create_file(staged.root(), &Name::new("conf")?, Permissions::new(0o600))?;
            fs.write(&mut file, b"setting = 1\n")?;
            let sealed = object::seal(staged, None, &home, fs).map_err(store_io)?;
            object::publish(sealed, Area::Shared, &home, fs).map_err(store_io)?;
            Ok(())
        },
        |fs, _| {
            let home = home(&fs).map_err(|error| error.to_string())?;
            object::sweep(&home, &fs, &[]).map_err(|error| error.to_string())?;
            complete(&fs)
        },
    )
    .unwrap_or_else(|violation| panic!("{violation}"));
    assert!(exploration.images > exploration.cuts, "{exploration:?}");
}

fn store_io(error: StoreError) -> io::Error {
    match error {
        StoreError::Io(error) => error,
        other => io::Error::other(other),
    }
}

/// A home object sealed beside the root it is named in, its root closed
/// before the rename, and named with no barrier of its own (#649): under
/// every power loss, with the barrier the caller then takes and the sweep
/// recovery runs, every object of the store is whole and closed, and the
/// object is either named or absent.
// claim: STORE-21
#[test]
fn a_home_object_sealed_before_its_name_is_whole_or_absent() {
    use gripsack_engine::port::{Fs, Name, Permissions};
    use gripsack_engine::store::{Area, object};
    let initial = MemFs::new();
    home(&initial).unwrap();
    let initial = initial.settled();
    let exploration = explore(
        &initial,
        CrashKinds::Both,
        PendingBound(14),
        |fs| {
            let home = home(fs).map_err(store_io)?;
            for (leaf, bytes) in [("conf", b"setting = 1\n".as_slice()), ("rc", b"rc\n")] {
                let staged = object::stage_beside(&home, Area::Shared, fs)?;
                let mut file =
                    fs.create_file(staged.root(), &Name::new(leaf)?, Permissions::new(0o600))?;
                fs.write(&mut file, bytes)?;
                let sealed = object::seal_closed(staged, &home, fs).map_err(store_io)?;
                object::name_beside(sealed, Area::Shared, &home, fs).map_err(store_io)?;
            }
            fs.sync_dir(home.store())?;
            Ok(())
        },
        |fs, point| {
            let home = home(&fs).map_err(|error| error.to_string())?;
            object::sweep(&home, &fs, &[]).map_err(|error| error.to_string())?;
            if point.completed && objects(&fs).len() != 2 {
                return Err(format!("returned with {:?}", objects(&fs)));
            }
            finished(&fs)
        },
    )
    .unwrap_or_else(|violation| panic!("{violation}"));
    assert!(exploration.images > exploration.cuts, "{exploration:?}");
}

/// Two publishers of the same home object: the second finds the name
/// taken, removes its closed staged copy and keeps the first (#649).
// claim: STORE-21
#[test]
fn a_taken_name_keeps_the_object_there() {
    use gripsack_engine::port::{Fs, Name, Permissions};
    use gripsack_engine::store::{Area, object};
    let fs = MemFs::new();
    let home = home(&fs).unwrap();
    let mut digests = Vec::new();
    for _ in 0..2 {
        let staged = object::stage_beside(&home, Area::Shared, &fs).unwrap();
        let mut file = fs
            .create_file(
                staged.root(),
                &Name::new("conf").unwrap(),
                Permissions::new(0o600),
            )
            .unwrap();
        fs.write(&mut file, b"same\n").unwrap();
        let sealed = object::seal_closed(staged, &home, &fs).unwrap();
        digests.push(object::name_beside(sealed, Area::Shared, &home, &fs).unwrap());
    }
    assert_eq!(digests[0], digests[1]);
    assert_eq!(objects(&fs), [digests[0].to_string()]);
    assert!(!object::leftovers(&home, &fs).unwrap());
    finished(&fs).unwrap();
}

/// A tree of more files than one batch of barriers (#770): every file is
/// synced, at its final mode, before the tree has its name.
#[test]
fn every_file_of_a_large_tree_is_synced_before_its_name() {
    use gripsack_engine::port::{Boundary, Fs, FsRead, Name, Permissions};
    use gripsack_engine::store::{Area, object};
    let fs = MemFs::new();
    let home = home(&fs).unwrap();
    let staged = object::stage_beside(&home, Area::Shared, &fs).unwrap();
    let sub = Name::new("sub").unwrap();
    fs.create_dir(staged.root(), &sub, Permissions::new(0o700))
        .unwrap();
    let inner = fs.open_dir(staged.root(), &sub).unwrap();
    for i in 0..600 {
        let dir = if i % 2 == 0 { staged.root() } else { &inner };
        let mut file = fs
            .create_file(
                dir,
                &Name::new(format!("f{i}")).unwrap(),
                Permissions::new(0o600),
            )
            .unwrap();
        fs.write(&mut file, format!("{i}\n").as_bytes()).unwrap();
    }
    let from = fs.trace().len();
    let sealed = object::seal_closed(staged, &home, &fs).unwrap();
    object::name_beside(sealed, Area::Shared, &home, &fs).unwrap();
    let trace = fs.trace();
    let named = trace
        .iter()
        .skip(from)
        .position(|event| event.boundary == Boundary::TreePublish)
        .unwrap();
    let synced = trace
        .iter()
        .skip(from)
        .take(named)
        .filter(|event| event.boundary == Boundary::FileSync)
        .count();
    assert_eq!(synced, 600);
    finished(&fs).unwrap();
}

// claim: STORE-28
// A directory of the workspace taken into the store, killed or powered off
// at any step: no object or the whole tree, the workspace as it was, and the
// next command ends with the object.
#[test]
fn a_directory_taken_at_every_cut() {
    let start = MemFs::new();
    support::world::file(&start, "/ws/d/bin/tool", b"#!/bin/sh\n", 0o755);
    support::world::file(&start, "/ws/d/note", b"n\n", 0o644);
    let start = start.settled();
    let rel = gripsack_manifest::names::RelPath::new("d").unwrap();
    let io_error = |error| match error {
        StoreError::Io(error) => error,
        other => io::Error::other(other),
    };
    let take = |fs: &MemFs| -> io::Result<Sha256> {
        let workspace = support::world::dir(fs, "/ws");
        let from = directory::Directory {
            workspace: &workspace,
            path: std::path::Path::new("/ws"),
            rel: &rel,
            exclude: &[],
        };
        let home = home(fs).map_err(io_error)?;
        let (tree, entries) = directory::read(fs, &from, std::path::Path::new("/state"), true)
            .map_err(io::Error::other)?;
        let staged = directory::stage(fs, &home, &entries)?;
        object::seal(staged, Some(&tree), &home, fs)
            .and_then(|sealed| object::publish(sealed, Area::Shared, &home, fs))
            .map_err(io_error)
    };
    let digest = take(&start.settled()).unwrap();
    let exploration = explore(
        &start,
        CrashKinds::Both,
        PendingBound(14),
        |fs| take(fs).map(drop),
        |fs, point| {
            complete(&fs)?;
            if point.completed && objects(&fs) != [digest.to_string()] {
                return Err("the directory was taken and its object is not durable".into());
            }
            let again = take(&fs).map_err(|error| error.to_string())?;
            if again != digest || objects(&fs) != [digest.to_string()] {
                return Err(format!("the next command gave {again}: {:?}", objects(&fs)));
            }
            finished(&fs)
        },
    )
    .unwrap_or_else(|violation| panic!("{violation}"));
    assert!(exploration.cuts > 20, "{exploration:?}");
}
