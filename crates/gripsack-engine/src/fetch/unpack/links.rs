//! Spec: docs/spec/store.md
//!
//! Link graph admission, independent of member order. Conda packages may
//! refer to other packages; only the assembled prefix is a complete graph.
//!
//! A lexical `..` check is insufficient: `d/up -> ..` followed by
//! `leak -> d/up/../sentinel` crosses the root only after resolving
//! the first link. Directory names here include implicit parents, so
//! forward targets and archive order have the same result.

use super::UnpackError;
use crate::fetch::limits::FetchLimits;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use super::paths;

/// Bound recursion even if the entry cap permits a very long link chain.
const MAX_LINK_HOPS: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    Complete,
    CondaPackage,
}

/// A no-follow lookup of one name below the root being validated.
pub(crate) enum LinkNode<'a> {
    Directory,
    File,
    Symlink(Cow<'a, Path>),
}

#[derive(Debug)]
pub(super) enum Kind {
    Directory { explicit: bool },
    Regular,
    Symlink(PathBuf),
    HardLink(PathBuf),
}

pub(super) struct Graph {
    nodes: BTreeMap<PathBuf, Kind>,
    entry_limit: usize,
    entries: usize,
    metadata_limit: u64,
    metadata_bytes: u64,
}

impl Graph {
    pub(super) fn new(limits: FetchLimits) -> Self {
        Self {
            nodes: BTreeMap::new(),
            entry_limit: limits.archive_entries.get(),
            entries: 0,
            metadata_limit: limits.decoder_bytes.get().min(64 * 1024 * 1024),
            metadata_bytes: 0,
        }
    }

    fn charge(&mut self, bytes: usize) -> Result<(), UnpackError> {
        self.metadata_bytes = self
            .metadata_bytes
            .checked_add(bytes as u64 + 128)
            .filter(|total| *total <= self.metadata_limit)
            .ok_or_else(|| UnpackError::PayloadTooLarge {
                what: "archive link graph metadata".into(),
                limit: self.metadata_limit,
            })?;
        Ok(())
    }

    /// `path` has already passed the archive's relative-name admission.
    /// Store implicit parents so resolving a target does not depend on
    /// whether a directory had an explicit member or was emitted later.
    pub(super) fn insert(&mut self, path: PathBuf, kind: Kind) -> Result<(), UnpackError> {
        if path.as_os_str().is_empty() {
            return Err(paths::violation(
                &path,
                "entry does not name a payload child",
            ));
        }
        if self.entries == self.entry_limit {
            return Err(UnpackError::TooManyEntries {
                limit: self.entry_limit,
            });
        }
        self.entries += 1;
        let target_len = match &kind {
            Kind::Symlink(target) | Kind::HardLink(target) => {
                if target.as_os_str().is_empty()
                    || target.as_os_str().len() > 4096
                    || target.as_os_str().as_encoded_bytes().contains(&0)
                {
                    return Err(paths::violation(
                        &path,
                        "link target is empty, too long or contains NUL",
                    ));
                }
                target.as_os_str().len()
            }
            _ => 0,
        };
        if path.as_os_str().as_encoded_bytes().contains(&0) {
            return Err(paths::violation(&path, "name contains NUL"));
        }
        for parent in path
            .ancestors()
            .skip(1)
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            match self.nodes.get(parent) {
                Some(Kind::Directory { .. }) => {}
                Some(_) => {
                    return Err(paths::violation(
                        &path,
                        "entry is nested beneath a non-directory",
                    ));
                }
                None => {
                    self.charge(parent.as_os_str().len())?;
                    self.nodes
                        .insert(parent.to_owned(), Kind::Directory { explicit: false });
                }
            }
        }
        match self.nodes.get(&path) {
            Some(Kind::Directory { explicit: false }) if matches!(kind, Kind::Directory { .. }) => {
                if let Some(node) = self.nodes.get_mut(&path) {
                    *node = Kind::Directory { explicit: true };
                }
            }
            Some(_) => {
                return Err(paths::violation(
                    &path,
                    "duplicate or conflicting payload name",
                ));
            }
            None => {
                self.charge(path.as_os_str().len() + target_len)?;
                self.nodes.insert(path, kind);
            }
        }
        Ok(())
    }

    /// Hard links are copies of regular files in this archive, even for Conda.
    pub(super) fn validate(&self, scope: Scope) -> Result<(), UnpackError> {
        for (name, kind) in &self.nodes {
            match kind {
                Kind::Symlink(target) => {
                    let lookup = |path: &Path| {
                        Ok(self.nodes.get(path).map(|kind| match kind {
                            Kind::Directory { .. } => LinkNode::Directory,
                            Kind::Regular | Kind::HardLink(_) => LinkNode::File,
                            Kind::Symlink(target) => LinkNode::Symlink(Cow::Borrowed(target)),
                        }))
                    };
                    resolve(name, target, &lookup, scope, &mut BTreeSet::new(), &mut 0)?;
                }
                Kind::HardLink(target) => {
                    let target = paths::link_target(name, target, true)?;
                    if !matches!(self.nodes.get(&target), Some(Kind::Regular)) {
                        return Err(paths::violation(
                            name,
                            "hard link does not target a regular payload file",
                        ));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub(super) fn hard_links(&self) -> impl Iterator<Item = (&Path, &Path)> {
        self.nodes.iter().filter_map(|(name, kind)| match kind {
            Kind::HardLink(target) => Some((name.as_path(), target.as_path())),
            _ => None,
        })
    }

    pub(super) fn symlinks(&self) -> impl Iterator<Item = (&Path, &Path)> {
        self.nodes.iter().filter_map(|(name, kind)| match kind {
            Kind::Symlink(target) => Some((name.as_path(), target.as_path())),
            _ => None,
        })
    }

    pub(super) fn extend_from(&mut self, other: Self) -> Result<(), UnpackError> {
        for (path, kind) in other.nodes {
            if matches!(kind, Kind::Directory { explicit: false }) {
                continue;
            }
            self.insert(path, kind)?;
        }
        Ok(())
    }
}

/// Validate a symlink against the actual assembled prefix, including any
/// package that overlaid its target. `lookup` does not follow its final
/// component; all preceding components have already been resolved.
pub(crate) fn validate_prefix_symlink<'a>(
    name: &Path,
    target: &Path,
    lookup: impl Fn(&Path) -> Result<Option<LinkNode<'a>>, UnpackError>,
) -> Result<(), UnpackError> {
    resolve(
        name,
        target,
        &lookup,
        Scope::Complete,
        &mut BTreeSet::new(),
        &mut 0,
    )
    .map(drop)
}

/// Return the resolved name and whether it can be traversed as a directory.
/// Only while checking a Conda package may an unknown component stand for
/// a possible directory. Keep walking: a later `..` may still escape, or
/// lead back to a known non-directory. The prefix repeats the walk strictly.
fn resolve<'a>(
    name: &Path,
    target: &Path,
    lookup: &impl Fn(&Path) -> Result<Option<LinkNode<'a>>, UnpackError>,
    scope: Scope,
    visiting: &mut BTreeSet<PathBuf>,
    hops: &mut usize,
) -> Result<(PathBuf, bool), UnpackError> {
    if *hops == MAX_LINK_HOPS || !visiting.insert(name.to_owned()) {
        return Err(paths::violation(
            name,
            "link cycle or traversal bound exceeded",
        ));
    }
    *hops += 1;
    let mut resolved = name.parent().unwrap_or(Path::new("")).to_owned();
    let mut directory = true;
    for part in target.components() {
        if !directory {
            return Err(paths::violation(name, "link crosses a non-directory"));
        }
        match part {
            Component::Normal(value) => {
                resolved.push(value);
                match lookup(&resolved)? {
                    Some(LinkNode::Directory) => {}
                    Some(LinkNode::File) => directory = false,
                    Some(LinkNode::Symlink(next)) => {
                        (resolved, directory) =
                            resolve(&resolved, &next, lookup, scope, visiting, hops)?;
                    }
                    None if scope == Scope::CondaPackage => {}
                    None => {
                        return Err(paths::violation(name, "link target is not in the payload"));
                    }
                }
            }
            Component::CurDir => {}
            Component::ParentDir if resolved.pop() => {}
            Component::ParentDir => {
                return Err(paths::violation(name, "composed link escapes the payload"));
            }
            _ => return Err(paths::violation(name, "link target is absolute")),
        }
    }
    // Path::components normalizes a trailing separator or `/.`, although
    // either still requires a directory when the OS follows the link.
    let bytes = target.as_os_str().as_encoded_bytes();
    if !directory && (bytes.ends_with(b"/") || bytes.ends_with(b"/.")) {
        return Err(paths::violation(name, "link crosses a non-directory"));
    }
    visiting.remove(name);
    Ok((resolved, directory))
}
