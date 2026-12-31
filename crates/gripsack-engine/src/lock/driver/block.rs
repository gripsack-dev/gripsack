//! Spec: docs/spec/lock.md
//!
//! The block of one tool as the lock writes it.

use super::report::{Line, PackageChanges};
use crate::lock::infer::{Commands, Needs};
use crate::store;
use gripsack_manifest::diag::{Code, Diagnostic, Spanned};
use gripsack_manifest::lock::{self as lockfile, Fact, LockedTool, Platform, Trust};
use gripsack_manifest::model::{self, Manifest, Tool};
use gripsack_manifest::names::{self, CommandName, HttpsUrl, ToolName, Version};
use gripsack_manifest::spec::SpecDigest;

/// A tool as the file declares it: what every refusal names and what its
/// lock block is written from.
#[derive(Clone, Copy)]
pub(super) struct Declared<'a> {
    pub(super) manifest: &'a Manifest,
    pub(super) name: &'a ToolName,
    pub(super) tool: &'a Spanned<Tool>,
    pub(super) spec: SpecDigest,
    /// The environment in use has the tool, so it has to run on this machine.
    pub(super) in_use: bool,
}

/// A tree that was published.
pub(super) struct Published {
    pub(super) tree: store::Sha256,
    pub(super) sha256: Option<store::Sha256>,
    pub(super) strip: usize,
    pub(super) bin: Commands,
    pub(super) needs: Needs,
}

impl Declared<'_> {
    pub(super) fn refuse(&self, code: Code, message: impl std::fmt::Display) -> Diagnostic {
        Diagnostic::new(code, format!("`{}`: {message}", self.name)).at(self.tool.span)
    }

    pub(super) fn locked(
        &self,
        version: String,
        inferred: Vec<Fact>,
        trust: Option<Trust>,
        platform: Platform,
    ) -> LockedTool {
        LockedTool {
            name: self.name.clone(),
            source: self.tool.value.source.clone(),
            requirement: self.tool.value.version.clone(),
            spec: self.spec,
            version,
            inferred,
            trust,
            channels: Vec::new(),
            platform,
            siblings: Vec::new(),
            raw: None,
        }
    }

    /// The facts a download's block says were worked out.
    pub(super) fn inferred(&self, asset: bool) -> Vec<Fact> {
        let tool = &self.tool.value;
        let mut facts = Vec::new();
        if asset && tool.asset.is_none() {
            facts.push(Fact::Asset);
        }
        facts.push(Fact::Strip);
        if tool.bin.is_none() {
            facts.push(Fact::Bin);
        }
        facts.push(Fact::Abi);
        facts
    }

    pub(super) fn launchers(
        &self,
    ) -> std::collections::BTreeMap<CommandName, lockfile::LockedLaunch> {
        let mut launch = std::collections::BTreeMap::new();
        if let Some(entries) = &self.tool.value.bin {
            for entry in entries {
                if let model::Bin::Launcher { name, run } = entry {
                    launch.insert(
                        name.clone(),
                        lockfile::LockedLaunch::from_spec(self.name, run),
                    );
                }
            }
        }
        launch
    }

    pub(super) fn platform(
        &self,
        url: Option<HttpsUrl>,
        asset_id: Option<u64>,
        done: &Published,
    ) -> Platform {
        Platform {
            url,
            asset_id,
            sha256: done.sha256.map(manifest_digest),
            tree: Some(manifest_digest(done.tree)),
            strip: done.sha256.and(u32::try_from(done.strip).ok()),
            bin: done.bin.clone(),
            launch: self.launchers(),
            glibc: needed_glibc(&done.needs),
            host_libraries: done.needs.libraries.clone(),
            packages: Vec::new(),
            parts: Vec::new(),
        }
    }

    pub(super) fn line(&self, version: &str, detail: impl Into<String>, bin: &Commands) -> Line {
        let mut commands: Vec<CommandName> = bin
            .keys()
            .cloned()
            .chain(self.launchers().into_keys())
            .collect();
        commands.sort();
        commands.dedup();
        Line {
            name: self.name.clone(),
            moved_from: None,
            version: version.to_owned(),
            detail: detail.into(),
            commands,
            packages: PackageChanges::default(),
            parts: Vec::new(),
            held: None,
            trust: None,
            warnings: Vec::new(),
        }
    }
}

/// A working tree infers nothing but the libc of the programs it names.
#[tauten::pure]
pub(super) fn tree_facts(needs: &Needs) -> Vec<Fact> {
    if needs.gnu || needs.musl {
        vec![Fact::Abi]
    } else {
        Vec::new()
    }
}

pub(super) fn manifest_digest(digest: store::Sha256) -> names::Sha256 {
    names::Sha256::from_bytes(*digest.as_bytes())
}

/// The most glibc the programs need, as the lock writes it.
#[tauten::pure]
pub(super) fn needed_glibc(needs: &Needs) -> Option<Version> {
    match needs.glibc.as_slice() {
        [major, minor, ..] => Version::new(&format!("{major}.{minor}")).ok(),
        _ => None,
    }
}

pub(super) fn listed(paths: &[String]) -> String {
    let quoted: Vec<String> = paths.iter().map(|path| format!("`{path}`")).collect();
    quoted.join(" or ")
}
