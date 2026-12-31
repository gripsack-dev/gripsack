//! Spec: docs/spec/store.md

//! Bounded archive unpacking through the REAL production unpacker.
//! Arbitrary bytes are content only: they are unpacked twice over the
//! engine's in-memory filesystem and once over the real `*at` adapter in a
//! sandbox directory, with fuzz-scale limits. No shadow decoder, no
//! input-derived path, no global env mutation beyond the sandbox's own.

mod contained;

use crate::sandbox::Sandbox;
use contained::{ENTRIES, EXPANDED, Entry, audit};
use gripsack_engine::fetch::limits::FetchLimits;
use gripsack_engine::fetch::unpack::{UnpackError, unpack};
use gripsack_engine::port::{Fs, FsRead, MemFs, MemSpool, Name, ObjectKind, Permissions};
use gripsack_host::authority::Files;
use gripsack_host::fs::RealFs;
use std::collections::BTreeMap;
use std::io::Cursor;
use std::num::{NonZeroU64, NonZeroUsize};
use std::path::{Path, PathBuf};

/// 0042 E fuzz-scale acquisition limits: 64 KiB download, 1 MiB
/// expanded, 128 entries, 8 MiB decoder memory.
fn limits() -> FetchLimits {
    FetchLimits {
        concurrent: NonZeroUsize::new(1).unwrap(),
        download_bytes: NonZeroU64::new(64 * 1024).unwrap(),
        expanded_bytes: NonZeroU64::new(EXPANDED).unwrap(),
        archive_entries: NonZeroUsize::new(ENTRIES).unwrap(),
        decoder_bytes: NonZeroU64::new(8 * 1024 * 1024).unwrap(),
    }
}

/// Outcome shape: identical inputs must produce identical results.
fn shape(result: &Result<(), UnpackError>) -> String {
    match result {
        Ok(()) => "ok".to_owned(),
        Err(error) => format!("err:{error}"),
    }
}

fn payload_dir<S: Fs>(fs: &S, name: &str) -> S::Dir {
    let root = fs.root().unwrap();
    let name = Name::new(name).unwrap();
    fs.create_dir(&root, &name, Permissions::new(0o755))
        .unwrap();
    fs.open_dir(&root, &name).unwrap()
}

fn run<S: Fs>(fs: &S, name: &str, input: &[u8]) -> (S::Dir, Result<(), UnpackError>) {
    let dir = payload_dir(fs, name);
    let result = unpack(
        fs,
        &dir,
        &MemSpool::new(),
        &mut Cursor::new(input.to_vec()),
        "payload.bin",
        limits(),
    );
    (dir, result.map(drop))
}

/// Every entry below `dir`, by relative path. The walk never follows symlinks.
fn snapshot<S: Fs>(fs: &S, dir: &S::Dir, prefix: &Path, out: &mut BTreeMap<PathBuf, Entry>) {
    for name in fs.read_dir(dir).unwrap() {
        let path = prefix.join(name.as_path());
        let meta = fs.metadata(dir, &name).unwrap();
        match meta.kind {
            ObjectKind::Dir => {
                out.insert(path.clone(), Entry::Dir);
                let child = fs.open_dir(dir, &name).unwrap();
                snapshot(fs, &child, &path, out);
            }
            ObjectKind::File => {
                let bytes = fs.read(dir, &name).unwrap();
                out.insert(
                    path,
                    Entry::File {
                        mode: meta.permissions.bits(),
                        bytes,
                    },
                );
            }
            ObjectKind::Symlink => {
                out.insert(path, Entry::Link(fs.read_link(dir, &name).unwrap()));
            }
            ObjectKind::Other => panic!("extracted special file {path:?}"),
        }
    }
}

fn tree<S: Fs>(fs: &S, dir: &S::Dir) -> BTreeMap<PathBuf, Entry> {
    let mut out = BTreeMap::new();
    snapshot(fs, dir, Path::new(""), &mut out);
    out
}

pub(crate) fn exercise(files: &Files, s: &Sandbox, input: &[u8]) {
    // The input never names a path: both destinations are harness constants.
    let fs = MemFs::new();
    let (a, first) = run(&fs, "out-a", input);
    let (b, second) = run(&fs, "out-b", input);
    // The same bytes through the real unpacker are deterministic.
    assert_eq!(shape(&first), shape(&second));
    let (tree_a, tree_b) = (tree(&fs, &a), tree(&fs, &b));
    assert_eq!(tree_a, tree_b);
    // Nothing was written next to the payload directories.
    assert_eq!(fs.read_dir(&fs.root().unwrap()).unwrap().len(), 2);
    if first.is_ok() {
        audit(&tree_a);
    }
    // The real adapter agrees with the fake on accept or refuse, and on the tree.
    let real = RealFs::new(&files.at(s.home()).unwrap());
    let (c, third) = run(&real, "out-c", input);
    assert_eq!(shape(&first), shape(&third));
    if third.is_ok() {
        let real_tree = tree(&real, &c);
        audit(&real_tree);
        assert_eq!(tree_a, real_tree);
    }
}
