//! Spec: docs/spec/lock.md
//!
//! The workspace's two files and the kernel's plan over them.

use super::Request;
use crate::port::FsRead;
use crate::store::directory;
use crate::workspace::{self, Workspace};
use gripsack_kernel::lock::{self as plan, Action, Key, NameId};
use gripsack_manifest::diag::{
    Code, Diagnostic, FileId, LockCode, Report, Severity, Sources, WorkspaceCode,
};
use gripsack_manifest::lock::{self as lockfile, Lock, PLATFORM};
use gripsack_manifest::model::Manifest;
use gripsack_manifest::names::ToolName;
use gripsack_manifest::spec::{self, SpecDigest};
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
                manifest: directory::observed(fs, &ws.dir, manifest),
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

/// What the plan does with one pin.
pub struct Step {
    pub name: ToolName,
    pub spec: SpecDigest,
    /// The other platform the pin is for; `None` is this `grip`'s own.
    pub sibling: Option<String>,
    pub action: Action,
}

/// The plan of the kernel with the names put back.
pub struct Plan {
    /// The declared tools by name, then the other pins of the lock.
    steps: Vec<Step>,
    settled: bool,
}

impl Plan {
    pub(super) fn steps(&self) -> &[Step] {
        &self.steps
    }

    /// Whether the lock answers the file already.
    pub(super) fn settled(&self) -> bool {
        self.settled
    }

    /// Whether another pin of `name` is made in this plan, so a pin of it that
    /// is dropped was replaced.
    pub(super) fn replaces(&self, name: &ToolName) -> bool {
        self.steps
            .iter()
            .any(|step| step.name == *name && matches!(step.action, Action::Resolve))
    }

    /// Whether a person is told of `step`: not of what is kept, of a pin that
    /// is only replaced, or of another platform's.
    fn tells(&self, step: &Step) -> bool {
        step.sibling.is_none()
            && match step.action {
                Action::Keep => false,
                Action::Drop => !self.replaces(&step.name),
                Action::Resolve | Action::Move => true,
            }
    }

    /// The names a person is told of, each with its action.
    pub(super) fn into_told(self) -> Vec<(String, Action)> {
        let told: Vec<bool> = self.steps.iter().map(|step| self.tells(step)).collect();
        self.steps
            .into_iter()
            .zip(told)
            .filter(|(_, told)| *told)
            .map(|(step, _)| (step.name.to_string(), step.action))
            .collect()
    }
}

/// The place of `item` in the sorted `table`, as the kernel's number for it.
fn number<T: Ord + ?Sized>(table: &[&T], item: &T) -> u32 {
    table
        .binary_search(&item)
        .ok()
        .and_then(|index| u32::try_from(index).ok())
        .unwrap_or(u32::MAX)
}

/// The plan of the kernel with the names put back. `Err` holds the names of
/// an update the file does not declare (`E0221`).
pub fn planned(manifest: &Manifest, lock: &Lock, request: &Request) -> Result<Plan, Vec<String>> {
    let declared = lockfile::declared(manifest);
    let asked: &[String] = match request {
        Request::Update(names) => names,
        Request::Complete | Request::UpdateAll => &[],
    };
    // Every pin the lock holds, with the platform when it is another one.
    let locked: Vec<(&ToolName, SpecDigest, Option<&str>)> = lock
        .tools
        .iter()
        .flat_map(|tool| {
            let siblings = tool.siblings.iter().map(|other| Some(&*other.platform));
            std::iter::once(None)
                .chain(siblings)
                .map(|platform| (&tool.name, tool.spec, platform))
        })
        .collect();
    // Names and platforms are interned: a number is the place among all of them.
    let names: Vec<&str> = declared
        .iter()
        .map(|(name, _)| name.as_str())
        .chain(locked.iter().map(|(name, _, _)| name.as_str()))
        .chain(asked.iter().map(String::as_str))
        .collect::<BTreeSet<&str>>()
        .into_iter()
        .collect();
    let platforms: Vec<&str> = std::iter::once(PLATFORM)
        .chain(locked.iter().filter_map(|(_, _, platform)| *platform))
        .collect::<BTreeSet<&str>>()
        .into_iter()
        .collect();
    let own = number(&platforms, PLATFORM);
    let key = |name: &ToolName, spec: SpecDigest, platform: Option<&str>| Key {
        platform: platform.map_or(own, |platform| number(&platforms, platform)),
        name: number(&names, name.as_str()),
        spec: digest(spec),
    };
    let pairs: Vec<(NameId, u64)> = declared
        .iter()
        .map(|(name, spec)| (number(&names, name.as_str()), digest(*spec)))
        .collect();
    let keys: Vec<Key> = locked
        .iter()
        .map(|(name, spec, platform)| key(name, *spec, *platform))
        .collect();
    let request = match request {
        Request::Complete => plan::Request::Complete,
        Request::UpdateAll => plan::Request::UpdateAll,
        Request::Update(asked) => {
            plan::Request::Update(asked.iter().map(|name| number(&names, name)).collect())
        }
    };
    let unknown = plan::unknown(&pairs, &request);
    if !unknown.is_empty() {
        return Err(unknown
            .into_iter()
            .filter_map(|id| names.get(usize::try_from(id).ok()?))
            .map(|name| (*name).to_owned())
            .collect());
    }
    let actions = plan::plan(own, &pairs, &keys, &request);
    let settled = plan::settled(&actions);
    let known: Vec<(Key, &ToolName, SpecDigest, Option<&str>)> = declared
        .iter()
        .map(|(name, spec)| (*name, *spec, None))
        .chain(locked)
        .map(|(name, spec, platform)| (key(name, spec, platform), name, spec, platform))
        .collect();
    let steps = actions
        .into_iter()
        .filter_map(|(key, action)| {
            let (_, name, spec, platform) = known.iter().find(|(known, ..)| {
                (known.platform, known.name, known.spec) == (key.platform, key.name, key.spec)
            })?;
            Some(Step {
                name: (*name).clone(),
                spec: *spec,
                sibling: platform.map(str::to_owned),
                action,
            })
        })
        .collect();
    Ok(Plan { steps, settled })
}

/// `E0221`: an update names tools the file does not declare.
fn undeclared(manifest: &Manifest, names: &[String]) -> Diagnostic {
    let quoted: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
    let mut declared: Vec<String> = manifest
        .declared()
        .iter()
        .map(|declaration| format!("`{}`", declaration.name))
        .collect();
    declared.dedup();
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
pub fn not_settled(manifest: &Manifest, lock: &Lock, plan: &Plan) -> Option<Diagnostic> {
    if plan.settled() {
        return None;
    }
    let mut stale: Vec<&Step> = plan.steps.iter().filter(|step| plan.tells(step)).collect();
    stale.sort_by(|a, b| a.name.cmp(&b.name));
    let mut names: Vec<String> = stale
        .iter()
        .map(|step| format!("`{}`", step.name))
        .collect();
    names.dedup();
    let mut diagnostic = Diagnostic::new(
        Code::Lock(LockCode::LockNotSettled),
        format!(
            "the lock is not settled and `--locked` forbids completing it: {}",
            names.join(", ")
        ),
    )
    .help("run `grip lock` and commit `gripsack.lock`, or drop `--locked`");
    let declared = manifest.declared();
    for step in stale {
        let name = &step.name;
        let changed = lock.tools.iter().any(|tool| {
            tool.name == *name
                && plan.steps().iter().any(|other| {
                    other.name == *name
                        && other.spec == tool.spec
                        && matches!(other.action, Action::Drop)
                })
        });
        let label = match step.action {
            Action::Keep => continue,
            Action::Resolve if changed => "changed since it was locked",
            Action::Resolve => "not in the lock",
            Action::Move => "moved by this update",
            Action::Drop => {
                let what = if declared.iter().any(|declaration| declaration.name == name) {
                    "another pin of "
                } else {
                    ""
                };
                diagnostic = diagnostic.note(format!(
                    "{what}`{name}` is in the lock and no longer in the file"
                ));
                continue;
            }
        };
        let declared = declared
            .iter()
            .find(|declaration| {
                declaration.name == name && spec::digest(manifest, declaration) == step.spec
            })
            .map(|declaration| declaration.tool.span);
        diagnostic = match (declared, diagnostic.primary) {
            (Some(span), None) => diagnostic.note(format!("`{name}` is {label}")).at(span),
            (Some(span), Some(_)) => diagnostic.label(span, label),
            (None, _) => diagnostic.note(format!("`{name}` is {label}")),
        };
    }
    Some(diagnostic)
}

pub(super) fn plan_of(loaded: &Loaded, request: &Request) -> Result<Plan, Report> {
    planned(&loaded.manifest, &loaded.lock, request)
        .map_err(|names| Report::one(undeclared(&loaded.manifest, &names)))
}
