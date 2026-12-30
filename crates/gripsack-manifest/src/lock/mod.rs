//! Spec: docs/spec/lock.md
//!
//! The `gripsack.lock` codec: the model, the reader, the writer, and what
//! the lock plan takes from a manifest and a lock (a name and a spec digest
//! per tool).

pub mod model;
mod raw;
pub mod read;
pub mod write;

pub use model::{
    Fact, Lock, LockedLaunch, LockedLaunchArg, LockedLaunchProgram, LockedTool, PLATFORM, Package,
    Part, Platform, RawBlock,
};
pub use read::read;
pub use write::write;

use crate::model::Manifest;
use crate::names::ToolName;
use crate::spec::{self, SpecDigest};
use std::collections::BTreeMap;

/// Every tool the file declares, in every environment, with its spec
/// digest, ascending by name: `declared` of `gripsack_kernel::lock::plan`.
#[tauten::pure]
pub fn declared(manifest: &Manifest) -> Vec<(&ToolName, SpecDigest)> {
    manifest
        .declared()
        .into_iter()
        .map(|(name, tool)| (name, spec::digest(manifest, name, &tool.value)))
        .collect()
}

/// Every tool of the lock with the spec digest it was locked for, ascending
/// by name: `locked` of `gripsack_kernel::lock::plan`.
#[tauten::pure]
pub fn locked(lock: &Lock) -> Vec<(&ToolName, SpecDigest)> {
    let mut locked: Vec<_> = lock
        .tools
        .iter()
        .map(|tool| (&tool.name, tool.spec))
        .collect();
    locked.sort();
    locked
}

/// Why the lock does not answer the manifest for one tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stale {
    /// Declared, not in the lock.
    Missing,
    /// Declared and in the lock, for another declaration.
    Changed,
    /// In the lock, not declared.
    Extra,
}

/// The tools for which the lock does not answer the manifest, ascending by
/// name; empty exactly when the lock is settled. It is the join of
/// [`declared`] and [`locked`]: what `plan` under `Complete` would resolve
/// (`Missing`, `Changed`) or drop (`Extra`). The kernel's `plan` (#505)
/// replaces it where a command decides what to do.
#[tauten::pure]
pub fn stale<'a>(manifest: &'a Manifest, lock: &'a Lock) -> Vec<(&'a ToolName, Stale)> {
    let declared = declared(manifest);
    let locked: BTreeMap<&ToolName, SpecDigest> = locked(lock).into_iter().collect();
    let wanted: BTreeMap<&ToolName, SpecDigest> = declared.iter().copied().collect();
    let mut stale: Vec<(&ToolName, Stale)> = declared
        .iter()
        .filter_map(|(name, spec)| match locked.get(name) {
            None => Some((*name, Stale::Missing)),
            Some(found) if found != spec => Some((*name, Stale::Changed)),
            Some(_) => None,
        })
        .chain(
            locked
                .keys()
                .filter(|name| !wanted.contains_key(*name))
                .map(|name| (*name, Stale::Extra)),
        )
        .collect();
    stale.sort();
    stale
}
