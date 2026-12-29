//! Spec: docs/spec/store.md
//! Every durability cut of a prefix built from a *published* Package.
mod support;
use gripsack_engine::fetch::conda::prefix::{self, Part, PrefixCaps, PrefixError};
use gripsack_engine::port::{
    Boundary, CrashKinds, Errno, Fs, FsRead, MemFs, PendingBound, Permissions, explore,
};
use gripsack_engine::store::{Area, Sha256, StoreError, object, tree};
use std::{io, path::Path};
use support::{home, name};

fn fixture(admitted: bool) -> (MemFs, Sha256, Sha256) {
    let fs = MemFs::new();
    fs.model_prefix_admission(admitted);
    let home = home(&fs).unwrap();
    let st = object::stage(&home, &fs).unwrap();
    let mut f = fs
        .create_file(st.root(), &name("tool"), Permissions::new(0o700))
        .unwrap();
    fs.write(&mut f, b"sealed SDK\n").unwrap();
    fs.symlink(st.root(), &name("current-tool"), Path::new("tool"))
        .unwrap();
    fs.create_dir(st.root(), &name("nested"), Permissions::new(0o700))
        .unwrap();
    let nested = fs.open_dir(st.root(), &name("nested")).unwrap();
    fs.create_dir(&nested, &name("empty"), Permissions::new(0o700))
        .unwrap();
    let sealed = object::seal(st, None, &home, &fs).unwrap();
    let archive = object::Hashed::of(b"fixture archive");
    let tree = object::publish_package(sealed, &archive, &home, &fs).unwrap();
    (fs.settled(), archive.digest(), tree)
}

fn build(fs: &MemFs, archive: Sha256, tree: Sha256) -> io::Result<()> {
    let h = home(fs).map_err(as_io)?;
    prefix::build(
        &[Part {
            name: "sdk",
            archive,
            tree: Some(tree),
        }],
        None,
        &PrefixCaps {
            fs,
            home: &h,
            store: Path::new("/state/store"),
        },
    )
    .map(drop)
    .map_err(|e| match e {
        PrefixError::Store(e) => as_io(e),
        other => io::Error::other(other),
    })
}
fn put(fs: &MemFs, dir: &gripsack_engine::port::MemDir, leaf: &str, bytes: &[u8]) {
    let mut file = fs
        .create_file(dir, &name(leaf), Permissions::new(0o700))
        .unwrap();
    fs.write(&mut file, bytes).unwrap();
}

/// An inserted link is overwritten at the same path by a private rewrite
/// or by a generated Python entry point. Keep a second alias so that this
/// really exercises the admitted planner rather than its all-private fallback.
#[test]
fn replacement_cannot_inherit_a_barrier() {
    for entry in [false, true] {
        let fs = MemFs::new();
        fs.model_prefix_admission(true);
        let h = home(&fs).unwrap();
        let pkg = |label: &[u8], populate: &dyn Fn(&gripsack_engine::port::MemDir)| {
            let s = object::stage(&h, &fs).unwrap();
            populate(s.root());
            let archive = object::Hashed::of(label);
            let tree =
                object::publish_package(object::seal(s, None, &h, &fs).unwrap(), &archive, &h, &fs)
                    .unwrap();
            (archive.digest(), tree)
        };
        let (a, at) = pkg(b"first", &|d| {
            put(&fs, d, "keep", b"shared");
            fs.create_dir(d, &name("bin"), Permissions::new(0o700))
                .unwrap();
            put(
                &fs,
                &fs.open_dir(d, &name("bin")).unwrap(),
                "cmd",
                b"old command",
            );
        });
        let (b, bt) = pkg(b"second", &|d| {
            fs.create_dir(d, &name("info"), Permissions::new(0o700))
                .unwrap();
            let info = fs.open_dir(d, &name("info")).unwrap();
            if entry {
                put(
                    &fs,
                    &info,
                    "link.json",
                    br#"{"noarch":{"type":"python","entry_points":["cmd = module:start"]}}"#,
                );
            } else {
                put(
                    &fs,
                    &info,
                    "paths.json",
                    br#"{"paths":[{"_path":"bin/cmd","prefix_placeholder":"@HERE@"}]}"#,
                );
                fs.create_dir(d, &name("bin"), Permissions::new(0o700))
                    .unwrap();
                put(
                    &fs,
                    &fs.open_dir(d, &name("bin")).unwrap(),
                    "cmd",
                    b"@HERE@/new",
                );
            }
        });
        let start = fs.settled();
        let p = prefix::prefix_digest([&a, &b]);
        let run = |f: &MemFs| {
            prefix::build(
                &[
                    Part {
                        name: "one",
                        archive: a,
                        tree: Some(at),
                    },
                    Part {
                        name: "two",
                        archive: b,
                        tree: Some(bt),
                    },
                ],
                Some("3.12"),
                &PrefixCaps {
                    fs: f,
                    home: &h,
                    store: Path::new("/state/store"),
                },
            )
            .map(drop)
            .map_err(|e| match e {
                PrefixError::Store(e) => as_io(e),
                other => io::Error::other(other),
            })
        };
        let control = start.snapshot();
        run(&control).unwrap();
        let root = control.open_dir(h.store(), &p.name().unwrap()).unwrap();
        let cmd = control.open_dir(&root, &name("bin")).unwrap();
        let expected = control.read(&cmd, &name("cmd")).unwrap();
        assert!(String::from_utf8_lossy(&expected).contains(&p.to_string()));
        let source = control.open_dir(h.store(), &a.name().unwrap()).unwrap();
        let original = control.open_dir(&source, &name("bin")).unwrap();
        let private = control.metadata(&cmd, &name("cmd")).unwrap().object;
        let shared = control.metadata(&source, &name("keep")).unwrap().object;
        assert_ne!(
            private,
            control.metadata(&original, &name("cmd")).unwrap().object
        );
        let synced: Vec<_> = control
            .trace()
            .into_iter()
            .filter(|e| e.boundary == Boundary::FileSync)
            .map(|e| e.object)
            .collect();
        assert!(synced.contains(&private) && !synced.contains(&shared));
        explore(
            &start,
            CrashKinds::Both,
            PendingBound(17),
            run,
            |cut, point| {
                if let Ok(root) = cut.open_dir(h.store(), &p.name().unwrap()) {
                    let bin = cut.open_dir(&root, &name("bin")).unwrap();
                    assert_eq!(cut.read(&bin, &name("cmd")).unwrap(), expected);
                    assert_eq!(
                        cut.metadata(&bin, &name("cmd")).unwrap().permissions.bits(),
                        0o555
                    );
                    assert_eq!(cut.read(&original, &name("cmd")).unwrap(), b"old command");
                } else {
                    assert!(!point.completed);
                }
                Ok(())
            },
        )
        .unwrap();
    }
}

fn as_io(e: StoreError) -> io::Error {
    match e {
        StoreError::Io(e) => e,
        other => io::Error::other(other),
    }
}

/// Start with a complete winner and a separately sealed losing stage that
/// shares its Package inode. Losing cleanup at any cut must not damage either.
#[test]
fn losing_publication() {
    let (fs, archive, source_tree) = fixture(true);
    build(&fs, archive, source_tree).unwrap();
    let prefix = prefix::prefix_digest([&archive]);
    let h = home(&fs).unwrap();
    let winner = fs
        .metadata(h.store(), &prefix.name().unwrap())
        .unwrap()
        .object;
    let dir = fs.open_dir(h.store(), &prefix.name().unwrap()).unwrap();
    let expected = tree::digest(&fs, &dir).unwrap();
    let start = fs.settled();
    explore(
        &start,
        CrashKinds::Both,
        PendingBound(12),
        |f| {
            let loser = object::stage(&h, f)?;
            f.hard_link(&dir, &name("tool"), loser.root(), &name("tool"))?;
            let sealed = object::seal(loser, None, &h, f).map_err(as_io)?;
            object::publish_prefix(sealed, &prefix, &h, f).map_err(as_io)
        },
        |cut, _| {
            object::sweep(&h, &cut, &[]).map_err(|e| e.to_string())?;
            assert_eq!(
                cut.metadata(h.store(), &prefix.name().unwrap())
                    .unwrap()
                    .object,
                winner
            );
            assert_eq!(tree::digest(&cut, &dir).unwrap(), expected);
            assert!(object::verify_package(&archive, &source_tree, &h, &cut).unwrap());
            Ok(())
        },
    )
    .unwrap();
}

// claim: STORE-14
#[test]
fn every_prefix_cut() {
    for (admitted, copy) in [(false, false), (true, false), (true, true)] {
        let (fs, archive, tree) = fixture(admitted);
        let prefix = prefix::prefix_digest([&archive]);
        let clean = fs.snapshot();
        let control = fs.snapshot();
        build(&control, archive, tree).unwrap();
        let link_at = control
            .trace()
            .iter()
            .position(|e| e.boundary == Boundary::Link)
            .unwrap();
        let exercise = |f: &MemFs| {
            if copy {
                f.fail_at(link_at, Errno::IO);
            }
            build(f, archive, tree)
        };
        exercise(&clean).unwrap();
        let h = home(&clean).unwrap();
        let expected = tree::digest(
            &clean,
            &clean.open_dir(h.store(), &prefix.name().unwrap()).unwrap(),
        )
        .unwrap();
        let events = clean.trace();
        let published = events
            .iter()
            .position(|e| e.boundary == Boundary::TreePublish)
            .unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|e| e.boundary == Boundary::Link)
                .count(),
            usize::from(!copy)
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| e.boundary == Boundary::FileSync)
                .count(),
            if admitted && !copy { 2 } else { 3 }
        );
        // An error at any pre-rename sync must prevent publication. Later sync
        // failures cannot undo the rename, but the caller cannot report success.
        for (at, e) in events
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e.boundary, Boundary::FileSync | Boundary::DirSync))
        {
            if copy {
                continue;
            } // MemFs injects one syscall failure per run.
            let attempt = fs.snapshot();
            attempt.fail_at(at, Errno::IO);
            assert!(build(&attempt, archive, tree).is_err(), "{e:?}");
            assert_eq!(
                attempt.metadata(h.store(), &prefix.name().unwrap()).is_ok(),
                at > published
            );
        }
        explore(
            &fs,
            CrashKinds::Both,
            PendingBound(15),
            exercise,
            |cut, point| {
                let h = home(&cut).map_err(|e| e.to_string())?;
                let package = cut.open_dir(h.store(), &archive.name().unwrap()).unwrap();
                let source = cut.metadata(&package, &name("tool")).unwrap();
                assert_eq!(source.permissions.bits(), 0o555);
                assert_eq!(tree::digest(&cut, &package).unwrap(), tree);
                match cut.open_dir(h.store(), &prefix.name().unwrap()) {
                    Ok(p) => {
                        assert_eq!(tree::digest(&cut, &p).unwrap(), expected);
                        assert_eq!(
                            cut.read_link(&p, &name("current-tool")).unwrap(),
                            Path::new("tool")
                        );
                        let target = cut.metadata(&p, &name("tool")).unwrap();
                        assert_eq!(source.object == target.object, !copy);
                        assert_eq!(target.permissions.bits(), 0o555);
                        let nested = cut.open_dir(&p, &name("nested")).unwrap();
                        assert_eq!(
                            cut.metadata(&p, &name("nested"))
                                .unwrap()
                                .permissions
                                .bits(),
                            0o555
                        );
                        assert_eq!(
                            cut.metadata(&nested, &name("empty"))
                                .unwrap()
                                .permissions
                                .bits(),
                            0o555
                        );
                        let record = cut.open_dir(&p, &name("conda-meta")).unwrap();
                        assert_eq!(
                            cut.metadata(&record, &name("gripsack-packages"))
                                .unwrap()
                                .permissions
                                .bits(),
                            0o444
                        );
                        assert_eq!(
                            cut.metadata(&record, &name("gripsack-tree"))
                                .unwrap()
                                .permissions
                                .bits(),
                            0o444
                        );
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound && !point.completed => (),
                    Err(e) => return Err(format!("published prefix missing at {point:?}: {e}")),
                }
                object::sweep(&h, &cut, &[]).map_err(|e| e.to_string())?;
                build(&cut, archive, tree).map_err(|e| e.to_string())?;
                assert!(object::present(&prefix, Area::Shared, &h, &cut).unwrap());
                let p = cut.open_dir(h.store(), &prefix.name().unwrap()).unwrap();
                assert_eq!(
                    cut.metadata(h.store(), &prefix.name().unwrap())
                        .unwrap()
                        .permissions
                        .bits(),
                    0o555
                );
                assert_eq!(tree::digest(&cut, &p).unwrap(), expected);
                Ok(())
            },
        )
        .unwrap();
    }
}
