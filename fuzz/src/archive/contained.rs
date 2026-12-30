//! Spec: docs/spec/store.md
//!
//! What an unpacked tree may hold, judged from its snapshot alone. Pure
//! (component `fuzz_checks`, D-0122).

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

/// The byte and entry limits the unpacker is given here.
pub(super) const EXPANDED: u64 = 1024 * 1024;
pub(super) const ENTRIES: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Entry {
    Dir,
    File { mode: u32, bytes: Vec<u8> },
    Link(PathBuf),
}

/// Independent containment audit of an extracted payload: entry and byte caps
/// plus link safety, re-derived here rather than trusted from the unpacker.
/// Every link is resolved inside the snapshot; one that leaves the payload,
/// cycles or dangles is a bug. This catches composed
/// `d/up -> ..; leak -> d/up/../sentinel` that a lexical-depth oracle misses.
pub(super) fn audit(tree: &BTreeMap<PathBuf, Entry>) {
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
