//! Spec: docs/spec/lock.md
//!
//! The workspace's two files and the kernel's plan over them.

use super::Request;
use crate::port::FsRead;
use crate::workspace::{self, Workspace};
use gripsack_kernel::lock::{self as plan, Action, NameId};
use gripsack_manifest::diag::{
    Code, Diagnostic, FileId, LockCode, Report, Severity, Sources, WorkspaceCode,
};
use gripsack_manifest::lock::{self as lockfile, Lock};
use gripsack_manifest::model::Manifest;
use gripsack_manifest::names::ToolName;
use gripsack_manifest::spec::SpecDigest;
use std::collections::BTreeSet;
use std::path::Path;

/// The two files of a workspace, read and accepted by their readers.
#[derive(Debug)]
pub struct Loaded {
    pub manifest: Manifest,
    /// The raw text of `gripsack.toml` as read.
    pub manifest_text: String,
    /// The [`FileId`] under which `manifest_text` was registered in `sources`.
    pub manifest_file: FileId,
    pub lock: Lock,
    /// The lock's text on disk, when there is one.
    pub lock_text: Option<String>,
    /// What the readers noted and did not refuse.
    pub warnings: Vec<Diagnostic>,
}

/// Read the workspace's two files; what either reader refuses is the report.
pub fn load<F: FsRead>(
    fs: &F,
    ws: &Workspace<F::Dir>,
    start: &Path,
    sources: &mut Sources,
) -> Result<Loaded, Report> {
    let files = workspace::read(fs, ws, start, sources);
    let refused = files
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity() == Severity::Error);
    match (
        files.manifest,
        files.manifest_text,
        files.manifest_file,
        files.lock,
        refused,
    ) {
        (Some(manifest), Some(manifest_text), Some(manifest_file), Some(lock), false) => {
            Ok(Loaded {
                manifest,
                manifest_text,
                manifest_file,
                lock,
                lock_text: files.lock_text,
                warnings: files.diagnostics,
            })
        }
        _ => Err(Report::new(files.diagnostics).unwrap_or_else(|| {
            Report::one(Diagnostic::new(
                Code::Workspace(WorkspaceCode::NoWorkspace),
                "the workspace cannot be read",
            ))
        })),
    }
}

fn digest(spec: SpecDigest) -> u64 {
    u64::from_le_bytes(*spec.as_bytes())
}

/// The plan of the kernel with the names put back: every name of the file
/// and of the lock with its action, the declared ones by name and then the
/// dropped ones. `Err` holds the names of an update the file does not
/// declare (`E0221`).
pub fn planned(
    manifest: &Manifest,
    lock: &Lock,
    request: &Request,
) -> Result<Vec<(String, Action)>, Vec<String>> {
    let declared = lockfile::declared(manifest);
    let locked = lockfile::locked(lock);
    let asked: &[String] = match request {
        Request::Update(names) => names,
        Request::Complete | Request::UpdateAll => &[],
    };
    // Names are interned: a name's number is its place among all of them.
    let table: Vec<&str> = declared
        .iter()
        .chain(&locked)
        .map(|(name, _)| name.as_str())
        .chain(asked.iter().map(String::as_str))
        .collect::<BTreeSet<&str>>()
        .into_iter()
        .collect();
    let id = |name: &str| -> NameId {
        table
            .binary_search(&name)
            .ok()
            .and_then(|index| NameId::try_from(index).ok())
            .unwrap_or(NameId::MAX)
    };
    let name = |id: NameId| -> String {
        usize::try_from(id)
            .ok()
            .and_then(|index| table.get(index))
            .map(|name| (*name).to_owned())
            .unwrap_or_default()
    };
    let numbered = |tools: &[(&ToolName, SpecDigest)]| -> Vec<(NameId, u64)> {
        tools
            .iter()
            .map(|(name, spec)| (id(name.as_str()), digest(*spec)))
            .collect()
    };
    let (declared, locked) = (numbered(&declared), numbered(&locked));
    let request = match request {
        Request::Complete => plan::Request::Complete,
        Request::UpdateAll => plan::Request::UpdateAll,
        Request::Update(names) => {
            plan::Request::Update(names.iter().map(|name| id(name)).collect())
        }
    };
    let unknown = plan::unknown(&declared, &request);
    if !unknown.is_empty() {
        return Err(unknown.into_iter().map(name).collect());
    }
    Ok(plan::plan(&declared, &locked, &request)
        .into_iter()
        .map(|(id, action)| (name(id), action))
        .collect())
}

/// `E0221`: an update names tools the file does not declare.
fn undeclared(manifest: &Manifest, names: &[String]) -> Diagnostic {
    let quoted: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
    let declared: Vec<String> = manifest
        .declared()
        .iter()
        .map(|(name, _)| format!("`{name}`"))
        .collect();
    let help = if declared.is_empty() {
        String::from("the file declares no tool: add one to `[tools]` and run `grip lock`")
    } else {
        format!("name a tool the file declares: {}", declared.join(", "))
    };
    Diagnostic::new(
        Code::Lock(LockCode::UndeclaredUpdate),
        format!(
            "`grip update` names {}, which `gripsack.toml` does not declare",
            quoted.join(", ")
        ),
    )
    .help(help)
}

/// `E0220`: under `--locked` the lock must already answer the file. `None`
/// when the plan is settled.
pub fn not_settled(
    manifest: &Manifest,
    lock: &Lock,
    plan: &[(String, Action)],
) -> Option<Diagnostic> {
    let mut stale: Vec<&(String, Action)> = plan
        .iter()
        .filter(|(_, action)| !matches!(action, Action::Keep))
        .collect();
    if stale.is_empty() {
        return None;
    }
    stale.sort_by(|a, b| a.0.cmp(&b.0));
    let names: Vec<String> = stale.iter().map(|(name, _)| format!("`{name}`")).collect();
    let mut diagnostic = Diagnostic::new(
        Code::Lock(LockCode::LockNotSettled),
        format!(
            "the lock is not settled and `--locked` forbids completing it: {}",
            names.join(", ")
        ),
    )
    .help("run `grip lock` and commit `gripsack.lock`, or drop `--locked`");
    for (name, action) in stale {
        let in_lock = lock.tools.iter().any(|tool| tool.name.as_str() == name);
        let label = match action {
            Action::Keep => continue,
            Action::Resolve if in_lock => "changed since it was locked",
            Action::Resolve => "not in the lock",
            Action::Move => "moved by this update",
            Action::Drop => {
                diagnostic =
                    diagnostic.note(format!("`{name}` is in the lock and no longer in the file"));
                continue;
            }
        };
        let declared = manifest
            .declared()
            .into_iter()
            .find(|(declared, _)| declared.as_str() == name)
            .map(|(_, tool)| tool.span);
        diagnostic = match (declared, diagnostic.primary) {
            (Some(span), None) => diagnostic.note(format!("`{name}` is {label}")).at(span),
            (Some(span), Some(_)) => diagnostic.label(span, label),
            (None, _) => diagnostic.note(format!("`{name}` is {label}")),
        };
    }
    Some(diagnostic)
}

pub(super) fn plan_of(loaded: &Loaded, request: &Request) -> Result<Vec<(String, Action)>, Report> {
    planned(&loaded.manifest, &loaded.lock, request)
        .map_err(|names| Report::one(undeclared(&loaded.manifest, &names)))
}

pub(super) fn settled(plan: &[(String, Action)]) -> bool {
    let numbered: Vec<(NameId, Action)> = plan
        .iter()
        .map(|(_, action)| {
            (
                0,
                match action {
                    Action::Keep => Action::Keep,
                    Action::Resolve => Action::Resolve,
                    Action::Move => Action::Move,
                    Action::Drop => Action::Drop,
                },
            )
        })
        .collect();
    plan::settled(&numbered)
}
