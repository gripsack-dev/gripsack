//! Spec: docs/spec/lock.md
//!
//! What a resolution says it did: the tools it moved, and what moved in them.

use gripsack_manifest::diag::Diagnostic;
use gripsack_manifest::lock as lockfile;
use gripsack_manifest::names::{self, CommandName, RelPath, ToolName};

/// A `github:` tool held back by its version requirement in `gripsack.toml`
/// when a newer eligible release exists (`#799`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub newest: String,
    pub requirement: String,
}

/// One tool that was resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub name: ToolName,
    /// The version the lock had for the tool when the request moved it;
    /// `None` for a tool that is new or whose declaration changed.
    pub moved_from: Option<String>,
    /// The release tag or the commit; empty for a tool that has neither.
    pub version: String,
    /// Where the bytes come from: the asset, the file, the repository.
    pub detail: String,
    pub commands: Vec<CommandName>,
    /// Changes inside the solve, when a previous Conda pin existed.
    pub packages: PackageChanges,
    /// The parts whose bytes moved, for a `url:` tool made of parts that
    /// was locked before (#633), in ascending order of path.
    pub parts: Vec<PartChange>,
    /// Present for a `github:` tool whose version requirement holds it behind
    /// a newer eligible release (`#799`).
    pub held: Option<Held>,
    /// Who vouches for the bytes; `None` for a tool that pins none.
    pub trust: Option<lockfile::Trust>,
    /// What locking the tool noted and did not refuse: `W0308`.
    pub warnings: Vec<Diagnostic>,
}

/// A bounded summary of a solve diff, ordered by package name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PackageChanges {
    pub rows: Vec<PackageChange>,
    pub omitted: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageChange {
    Added(lockfile::Package),
    Removed(lockfile::Package),
    Changed(lockfile::Package, lockfile::Package),
}

/// A part of a tool made of parts whose bytes moved: its path, and its
/// digest before and after; `None` on the side where it is not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartChange {
    pub path: RelPath,
    pub old: Option<names::Sha256>,
    pub new: Option<names::Sha256>,
}

/// The parts whose digest differs between two pins, by path.
pub(super) fn changed_parts(old: &[lockfile::Part], new: &[lockfile::Part]) -> Vec<PartChange> {
    let mut paths: Vec<&RelPath> = old.iter().chain(new).map(|part| &part.path).collect();
    paths.sort();
    paths.dedup();
    paths
        .into_iter()
        .filter_map(|path| {
            let digest = |parts: &[lockfile::Part]| {
                parts
                    .iter()
                    .find(|part| &part.path == path)
                    .map(|part| part.sha256)
            };
            let (old, new) = (digest(old), digest(new));
            (old != new).then(|| PartChange {
                path: path.clone(),
                old,
                new,
            })
        })
        .collect()
}

pub(super) fn changed_packages(
    old: &[lockfile::Package],
    new: &[lockfile::Package],
) -> PackageChanges {
    let mut changes = PackageChanges::default();
    if old == new {
        return changes;
    }
    let mut by_name = std::collections::BTreeMap::new();
    for package in old {
        by_name.entry(&package.name).or_insert((None, None)).0 = Some(package);
    }
    for package in new {
        by_name.entry(&package.name).or_insert((None, None)).1 = Some(package);
    }
    for (before, after) in by_name.into_values().filter(|(old, new)| old != new) {
        if changes.rows.len() == 20 {
            changes.omitted = changes.omitted.saturating_add(1);
            continue;
        }
        let change = match (before, after) {
            (None, Some(new)) => PackageChange::Added(new.clone()),
            (Some(old), None) => PackageChange::Removed(old.clone()),
            (Some(old), Some(new)) => PackageChange::Changed(old.clone(), new.clone()),
            (None, None) => continue,
        };
        changes.rows.push(change);
    }
    changes
}

/// What [`ensure`] did, or under [`Mode::Check`] would do.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Outcome {
    /// The tools that were resolved, by name.
    pub resolved: Vec<Line>,
    /// The tools that left the lock because the file no longer declares them.
    pub dropped: Vec<ToolName>,
    /// The lock on disk is not the result.
    pub changed: bool,
    /// The result was written.
    pub written: bool,
    /// Project environments with different digests across a written update.
    pub changed_environments: Vec<String>,
}
