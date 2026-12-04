//! Spec: docs/spec/store.md

//! Bounded archive unpacking through the REAL production unpacker.
//! Arbitrary bytes are content only: they are unpacked twice over the
//! engine's in-memory filesystem and once over the real `*at` adapter in a
//! sandbox directory, with fuzz-scale limits. No shadow decoder, no
//! input-derived path, no global env mutation beyond the sandbox's own.

use crate::sandbox::Sandbox;
use gripsack_engine::fetch::limits::FetchLimits;
use gripsack_engine::fetch::unpack::{Spool, UnpackError, unpack};
use gripsack_engine::port::{MemFs, Name, ObjectKind, Permissions, Storage};
use gripsack_host::fs::RealFs;
use std::collections::BTreeMap;
use std::io::Cursor;
use std::num::{NonZeroU64, NonZeroUsize};
use std::path::{Component, Path, PathBuf};

/// 0042 E fuzz-scale acquisition limits: 64 KiB download, 1 MiB
/// expanded, 128 entries, 8 MiB decoder memory.
const EXPANDED: u64 = 1024 * 1024;
const ENTRIES: usize = 128;

fn limits() -> FetchLimits {
    FetchLimits {
        concurrent: NonZeroUsize::new(1).unwrap(),
        download_bytes: NonZeroU64::new(64 * 1024).unwrap(),
        expanded_bytes: NonZeroU64::new(EXPANDED).unwrap(),
        archive_entries: NonZeroUsize::new(ENTRIES).unwrap(),
        decoder_bytes: NonZeroU64::new(8 * 1024 * 1024).unwrap(),
    }
}

struct Memory;

impl Spool for Memory {
    type File = Cursor<Vec<u8>>;
    fn create(&self) -> std::io::Result<Self::File> {
        Ok(Cursor::new(Vec::new()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    Dir,
    File { mode: u32, bytes: Vec<u8> },
    Link(PathBuf),
}

/// Outcome shape: identical inputs must produce identical results.
fn shape(result: &Result<(), UnpackError>) -> String {
    match result {
        Ok(()) => "ok".to_owned(),
        Err(error) => format!("err:{error}"),
    }
}

fn payload_dir<S: Storage>(fs: &S, name: &str) -> S::Dir {
    let root = fs.root().unwrap();
    let name = Name::new(name).unwrap();
    fs.create_dir(&root, &name, Permissions::new(0o755))
        .unwrap();
    fs.open_dir(&root, &name).unwrap()
}

fn run<S: Storage>(fs: &S, name: &str, input: &[u8]) -> (S::Dir, Result<(), UnpackError>) {
    let dir = payload_dir(fs, name);
    let result = unpack(
        fs,
        &dir,
        &Memory,
        &mut Cursor::new(input.to_vec()),
        "payload.bin",
        limits(),
    );
    (dir, result)
}

/// Every entry below `dir`, by relative path. The walk never follows symlinks.
fn snapshot<S: Storage>(fs: &S, dir: &S::Dir, prefix: &Path, out: &mut BTreeMap<PathBuf, Entry>) {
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

fn tree<S: Storage>(fs: &S, dir: &S::Dir) -> BTreeMap<PathBuf, Entry> {
    let mut out = BTreeMap::new();
    snapshot(fs, dir, Path::new(""), &mut out);
    out
}

/// Independent containment audit of an extracted payload: entry and byte caps
/// plus link safety, re-derived here rather than trusted from the unpacker.
/// Every link is resolved inside the snapshot; one that leaves the payload,
/// cycles or dangles is a bug. This catches composed
/// `d/up -> ..; leak -> d/up/../sentinel` that a lexical-depth oracle misses.
fn audit(tree: &BTreeMap<PathBuf, Entry>) {
    assert!(
        tree.len() <= ENTRIES,
        "{} extracted entries exceed the cap",
        tree.len()
    );
    let bytes: u64 = tree
        .values()
        .map(|entry| match entry {
            Entry::File { bytes, .. } => bytes.len() as u64,
            _ => 0,
        })
        .sum();
    assert!(bytes <= EXPANDED, "{bytes} extracted bytes exceed the cap");
    for (path, entry) in tree {
        if let Entry::File { mode, .. } = entry {
            assert_eq!(mode & !0o777, 0, "{path:?} kept special mode bits");
        }
        if let Entry::Link(target) = entry {
            resolve(tree, path, target, 0);
        }
    }
}

fn resolve(tree: &BTreeMap<PathBuf, Entry>, link: &Path, target: &Path, hops: usize) {
    assert!(hops < 64, "accepted link {link:?} cycles");
    let mut resolved = link.parent().unwrap_or(Path::new("")).to_owned();
    for part in target.components() {
        match part {
            Component::Normal(name) => {
                resolved.push(name);
                if let Some(Entry::Link(next)) = tree.get(&resolved) {
                    let next = next.clone();
                    let at = resolved.clone();
                    resolved = at.parent().unwrap_or(Path::new("")).to_owned();
                    resolve_into(tree, &at, &next, hops + 1, &mut resolved);
                }
            }
            Component::CurDir => {}
            Component::ParentDir => assert!(
                resolved.pop(),
                "accepted link {link:?} -> {target:?} resolves outside the payload"
            ),
            _ => panic!("accepted link {link:?} -> {target:?} is absolute"),
        }
    }
    assert!(
        resolved.as_os_str().is_empty() || tree.contains_key(&resolved),
        "accepted link {link:?} -> {target:?} is unresolved"
    );
}

fn resolve_into(
    tree: &BTreeMap<PathBuf, Entry>,
    link: &Path,
    target: &Path,
    hops: usize,
    resolved: &mut PathBuf,
) {
    assert!(hops < 64, "accepted link {link:?} cycles");
    for part in target.components() {
        match part {
            Component::Normal(name) => {
                resolved.push(name);
                if let Some(Entry::Link(next)) = tree.get(&*resolved) {
                    let next = next.clone();
                    let at = resolved.clone();
                    *resolved = at.parent().unwrap_or(Path::new("")).to_owned();
                    resolve_into(tree, &at, &next, hops + 1, resolved);
                }
            }
            Component::CurDir => {}
            Component::ParentDir => assert!(
                resolved.pop(),
                "accepted link {link:?} -> {target:?} resolves outside the payload"
            ),
            _ => panic!("accepted link {link:?} -> {target:?} is absolute"),
        }
    }
}

pub(crate) fn exercise(s: &Sandbox, input: &[u8]) {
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
    let real = RealFs::new(s.home());
    let (c, third) = run(&real, "out-c", input);
    assert_eq!(shape(&first), shape(&third));
    if third.is_ok() {
        let real_tree = tree(&real, &c);
        audit(&real_tree);
        assert_eq!(tree_a, real_tree);
    }
}
