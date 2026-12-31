//! Spec: docs/spec/lock.md
//!
//! The `gripsack.lock` codec: the model, the reader, the writer, and what
//! the lock plan takes from a manifest (a name and a spec digest per
//! declaration).

pub mod model;
mod raw;
pub mod read;
pub mod write;

pub use model::{
    Fact, Lock, LockedLaunch, LockedLaunchArg, LockedLaunchProgram, LockedTool, PLATFORM, Package,
    Part, Platform, RawBlock, Sibling, Trust,
};
pub use read::read;
pub use write::write;

use crate::layers::{self, Stated};
use crate::model::Manifest;
use crate::names::ToolName;
use crate::spec::{self, SpecDigest};

/// What the file declares, in every layer: each name with each spec digest
/// it is given, once, ascending: `declared` of `gripsack_kernel::lock::plan`.
#[tauten::pure]
pub fn declared(manifest: &Manifest) -> Vec<(&ToolName, SpecDigest)> {
    let mut declared: Vec<_> = manifest
        .declared()
        .iter()
        .map(|declaration| (declaration.name, spec::digest(manifest, declaration)))
        .collect();
    declared.sort();
    declared.dedup();
    declared
}

/// The glibc a pin is made for: the least that is stated for the
/// declarations it answers (`layers::stated_glibc`).
pub fn stated_glibc(manifest: &Manifest, name: &ToolName, spec: SpecDigest) -> Option<Stated> {
    manifest
        .declared()
        .iter()
        .filter(|declaration| {
            declaration.name == name && spec::digest(manifest, declaration) == spec
        })
        .filter_map(|declaration| layers::stated_glibc(manifest, declaration))
        .fold(None, layers::lesser)
}
