//! Spec: docs/spec/lock.md
//!
//! Complete or update a lock: the driver over `kernel::lock::plan`.
//!
//! [`ensure_locked`] and [`check`] take the read half of the filesystem and
//! nothing else, so `--locked` and `lock --check` cannot write or open a
//! connection (`LOCK-5`). [`ensure`] resolves the tools the plan names,
//! each against its source, and writes the lock when it changed: a tool the
//! plan keeps is not looked at, so its block stays byte for byte (`LOCK-7`).

use super::infer::{self, Commands, Needs};
use crate::fetch::bearer::{bearer, token_help};
use crate::fetch::checkout as git;
use crate::fetch::conda::channels::channel_urls;
use crate::fetch::conda::helper::HelperProcess;
use crate::fetch::conda::records::LockedPackage;
use crate::fetch::conda::tool::{self as conda, CondaCaps, CondaError};
use crate::fetch::download::{bare_name, sha256_of};
use crate::fetch::github::{self, Asset, ListError, Release, Repository, Wanted};
use crate::fetch::limits::FetchLimits;
use crate::fetch::mirrors::{self, Through, Via};
use crate::fetch::unpack::{self, Payload};
use crate::fetch::{FetchCaps, workers};
use crate::port::{
    Fs, FsRead, Host, Locks, Name, Net, NetLimits, NetSettings, ObjectKind, Permissions, Spawn,
    Spool,
};
use crate::progress::{Event, Progress};
use crate::state::home::State;
use crate::store::{self, Area, StoreError, object};
use crate::workspace::{self, LOCK, Workspace};
use gripsack_kernel::glob::Glob;
use gripsack_kernel::lock::{self as plan, Action, NameId};
use gripsack_kernel::mirror::Rule;
use gripsack_kernel::select::{self, Libc, Pick};
use gripsack_kernel::tree::{self, Entry};
use gripsack_kernel::version;
use gripsack_manifest::diag::{Code, Diagnostic, FileId, Report, Severity, Sources, Span, Spanned};
use gripsack_manifest::layers;
use gripsack_manifest::lock::{self as lockfile, Fact, Lock, LockedTool, Platform};
use gripsack_manifest::model::{self, Manifest, Source, Tool};
use gripsack_manifest::names::{
    self, CommandName, GithubHost, HttpsUrl, RelPath, ToolName, Version,
};
use gripsack_manifest::spec::{self, SpecDigest};
use std::collections::{BTreeSet, VecDeque};
use std::io;
use std::path::Path;
use std::thread::{Scope, ScopedJoinHandle};
use std::time::Duration;

/// What a command asks of the lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Resolve what is new or changed and move no other pin.
    Complete,
    /// Resolve every tool again.
    UpdateAll,
    /// Resolve these tools again, and what is new or changed.
    Update(Vec<String>),
}

/// What is done with the plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Resolve what the plan names and write the lock if it changed.
    Write,
    /// Compute the same result and write nothing.
    Check,
    /// Refuse with `E0220` unless the plan is settled.
    Locked,
}

/// What locking may use: the ports, the opened state directory, the
/// snapshot of the machine and the bounds of one download. No clock: a time
/// cannot enter the lock (`LOCK-6`).
#[derive(Debug)]
pub struct LockCaps<'a, F: Fs, N, S, P, L> {
    pub progress: crate::progress::Progress<'a>,
    /// The filesystem, held from its root.
    pub fs: &'a F,
    pub net: &'a N,
    /// For `git`.
    pub spawn: &'a S,
    /// For the Conda helper: the adapter's, which starts only the pinned one.
    pub helper: HelperProcess<'a>,
    pub spool: &'a P,
    /// The advisory locks of `$GRIPSACK_HOME/locks/`.
    pub locks: &'a L,
    pub host: &'a Host,
    /// The proxy and the certificates, for `git`.
    pub network: &'a NetSettings,
    pub state: &'a State<F::Dir>,
    /// The download mirrors of this machine. A request is routed through
    /// them and the lock records upstream's URL (docs/spec/store.md).
    pub mirrors: &'a [Rule],
    pub limits: FetchLimits,
    /// The time one request may take, retries included.
    pub time: Duration,
}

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
fn changed_parts(old: &[lockfile::Part], new: &[lockfile::Part]) -> Vec<PartChange> {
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

fn changed_packages(old: &[lockfile::Package], new: &[lockfile::Package]) -> PackageChanges {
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
                Code::NoWorkspace,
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
        Code::UndeclaredUpdate,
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
        Code::LockNotSettled,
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

fn plan_of(loaded: &Loaded, request: &Request) -> Result<Vec<(String, Action)>, Report> {
    planned(&loaded.manifest, &loaded.lock, request)
        .map_err(|names| Report::one(undeclared(&loaded.manifest, &names)))
}

/// `--locked`: the workspace's files when the lock already answers the
/// file for `request`, and `E0220` naming the tools when it does not.
/// Nothing is written and no connection is opened: the signature has no
/// port but `FsRead`.
pub fn ensure_locked<F: FsRead>(
    fs: &F,
    ws: &Workspace<F::Dir>,
    start: &Path,
    request: &Request,
    sources: &mut Sources,
) -> Result<Loaded, Report> {
    let loaded = load(fs, ws, start, sources)?;
    let plan = plan_of(&loaded, request)?;
    match not_settled(&loaded.manifest, &loaded.lock, &plan) {
        Some(diagnostic) => Err(Report::one(diagnostic)),
        None => Ok(loaded),
    }
}

/// What `request` would do to the lock: every tool the plan does not keep,
/// with its action, in the plan's order. Empty when the lock already
/// answers. It stops after the plan, so it needs no network and writes
/// nothing: the signature has no port but `FsRead`.
pub fn pending<F: FsRead>(
    fs: &F,
    ws: &Workspace<F::Dir>,
    start: &Path,
    request: &Request,
    sources: &mut Sources,
) -> Result<Vec<(String, Action)>, Report> {
    let loaded = load(fs, ws, start, sources)?;
    pending_in(&loaded, request)
}

/// As [`pending`], without reopening either file. A settled plan certifies
/// this pair, not whatever its paths name later.
pub fn pending_in(loaded: &Loaded, request: &Request) -> Result<Vec<(String, Action)>, Report> {
    let mut plan = plan_of(loaded, request)?;
    plan.retain(|(_, action)| !matches!(action, Action::Keep));
    Ok(plan)
}

/// `lock --check`: whether the lock already answers the file.
pub fn check<F: FsRead>(
    fs: &F,
    ws: &Workspace<F::Dir>,
    start: &Path,
    sources: &mut Sources,
) -> Result<bool, Report> {
    let loaded = load(fs, ws, start, sources)?;
    let plan = plan_of(&loaded, &Request::Complete)?;
    Ok(settled(&plan))
}

fn settled(plan: &[(String, Action)]) -> bool {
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

/// The name of the lock that serializes changes to one `gripsack.lock`:
/// `workspace-HASH`, the hash being of the workspace's path.
fn workspace_lock(ws: &Path) -> io::Result<Name> {
    let hash = store::Sha256::of(ws.as_os_str().as_encoded_bytes()).to_string();
    let short = hash.get(..16).unwrap_or(&hash);
    Ok(Name::new(format!("workspace-{short}"))?)
}

/// Acquire the exclusive workspace lock that serializes edits to `ws`.
pub(crate) fn lock_workspace<L: Locks>(
    ws: &Path,
    state_path: &Path,
    locks: &L,
) -> Result<L::Guard, Report> {
    workspace_lock(ws)
        .and_then(|name| locks.exclusive(&name))
        .map_err(|error| {
            Report::one(
                Diagnostic::new(
                    Code::StateDirectory,
                    format!(
                        "the workspace's lock in `{}` cannot be taken: {error}",
                        state_path.join("locks").display()
                    ),
                )
                .help("check the state directory's mode and run the command again"),
            )
        })
}

/// Resolve an in-memory `(Manifest, Lock)` pair without writing `gripsack.lock`.
/// Caller must hold the workspace lock.
pub(crate) fn resolve_loaded<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    ws: &Workspace<F::Dir>,
    loaded: &Loaded,
    request: &Request,
    caps: &LockCaps<'_, F, N, S, P, L>,
) -> Result<(Outcome, Lock, String), Report> {
    let plan = plan_of(loaded, request)?;
    if settled(&plan) {
        let text = loaded
            .lock_text
            .clone()
            .unwrap_or_else(|| lockfile::write(&loaded.lock));
        return Ok((Outcome::default(), loaded.lock.clone(), text));
    }
    // Recovery and GC sweep staging under the exclusive store lock. Keep
    // the shared guard until all workers have been joined and the lock written.
    let _store = Name::new("store")
        .map_err(io::Error::from)
        .and_then(|name| caps.locks.shared(&name))
        .map_err(|error| {
            Report::one(
                Diagnostic::new(
                    Code::StateDirectory,
                    format!("the store lock cannot be taken: {error}"),
                )
                .help("check the state directory's mode and run the command again"),
            )
        })?;
    let mut outcome = Outcome::default();
    let mut tools: Vec<LockedTool> = Vec::new();
    let mut refused: Vec<Diagnostic> = Vec::new();
    let declared = loaded.manifest.declared();
    let mut jobs = Vec::new();
    for (name, action) in &plan {
        let held = loaded
            .lock
            .tools
            .iter()
            .find(|tool| tool.name.as_str() == name);
        let declared = declared
            .binary_search_by(|(tool, _)| tool.as_str().cmp(name))
            .ok()
            .and_then(|index| declared.get(index).copied());
        match (action, held, declared) {
            (Action::Keep, Some(held), _) => tools.push(held.clone()),
            (Action::Drop, Some(held), _) => outcome.dropped.push(held.name.clone()),
            (Action::Resolve | Action::Move, held, Some((name, tool))) => {
                let job = Job {
                    caps,
                    ws,
                    manifest: &loaded.manifest,
                    previous_packages: held
                        .filter(|t| matches!(t.source, Source::Conda { .. }))
                        .map_or(&[], |t| t.platform.packages.as_slice()),
                    name,
                    tool,
                };
                jobs.push((job, held, action));
            }
            // The plan names only what one of the two lists holds.
            (Action::Keep | Action::Drop, None, _) | (Action::Resolve | Action::Move, _, None) => {}
        }
    }
    // One window counts tools from lookup through ordered consumption. Do
    // not burst a second window of connections ahead of the pin workers.
    std::thread::scope(|scope| {
        // Each tool in the window has one request in flight at a time, so a
        // lookup may fan its pages out over what the others leave of the
        // window: one tool four pages, two tools two each, more serially.
        let width = workers::WINDOW / jobs.len().clamp(1, workers::WINDOW);
        let mut jobs = jobs.iter().map(|(job, held, action)| {
            (job, *held, *action, job.start(scope, jobs.len() > 1, width))
        });
        let mut window: VecDeque<_> = jobs.by_ref().take(workers::WINDOW).collect();
        while !window.is_empty() {
            let mut batch = Vec::new();
            while batch.len() < workers::WINDOW {
                let Some((_, _, _, next)) = window.front() else {
                    break;
                };
                let remote = matches!(next, Input::Asset(_));
                if !remote && !batch.is_empty() {
                    break;
                }
                let parallel = remote && (!batch.is_empty() || window.len() > 1);
                if let Some((job, held, action, input)) = window.pop_front() {
                    batch.push((job, held, action, job.submit(scope, input, parallel)));
                }
                if !remote {
                    break;
                }
            }
            for (job, held, action, pending) in batch {
                match job.finish(pending, refused.len()) {
                    Ok(None) => {}
                    Ok(Some((mut tool, mut line))) => {
                        if let Some(previous) = held
                            && matches!(previous.source, Source::Conda { .. })
                            && matches!(tool.source, Source::Conda { .. })
                        {
                            line.packages = changed_packages(
                                &previous.platform.packages,
                                &tool.platform.packages,
                            );
                        }
                        if let Some(previous) = held
                            && matches!(previous.source, Source::UrlParts(_))
                            && matches!(tool.source, Source::UrlParts(_))
                        {
                            line.parts =
                                changed_parts(&previous.platform.parts, &tool.platform.parts);
                        }
                        if let (Action::Move, Some(held)) = (action, held) {
                            line.moved_from = Some(held.version.clone());
                            // Resolved to what the lock had: the block stays
                            // as it was written.
                            let mut before = held.clone();
                            before.raw = None;
                            if before == tool {
                                tool = held.clone();
                            }
                        }
                        caps.progress
                            .report(crate::progress::Event::Resolved(&line));
                        tools.push(tool);
                        outcome.resolved.push(line);
                    }
                    Err(diagnostic) => refused.push(diagnostic),
                }
                window.extend(jobs.next());
            }
        }
    });
    if let Some(report) = Report::new(refused) {
        return Err(report);
    }
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    let result = Lock {
        tools,
        keys: loaded.lock.keys.clone(),
        foreign: loaded.lock.foreign.clone(),
    };
    let text = lockfile::write(&result);
    outcome.changed = loaded.lock_text.as_deref() != Some(text.as_str());
    Ok((outcome, result, text))
}

/// Complete or update the lock of `ws` for a command started in `start`.
///
/// The files are read, the kernel plans, and the tools the plan names are
/// resolved against their sources; the rest of the lock is carried as it
/// was read. Under [`Mode::Write`] the result is written when it differs
/// from the file, through `gripsack.lock.tmp` and a rename, under the
/// workspace's lock. Every tool that cannot be resolved is in the report,
/// and then nothing is written.
pub fn ensure<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    ws: &Workspace<F::Dir>,
    start: &Path,
    request: &Request,
    mode: Mode,
    caps: &LockCaps<'_, F, N, S, P, L>,
    sources: &mut Sources,
) -> Result<(Outcome, Loaded), Report> {
    match (mode, request) {
        (Mode::Locked, _) => {
            let loaded = ensure_locked(caps.fs, ws, start, request, sources)?;
            return Ok((Outcome::default(), loaded));
        }
        (Mode::Check, Request::Complete) => {
            let loaded = load(caps.fs, ws, start, sources)?;
            let changed = !settled(&plan_of(&loaded, request)?);
            return Ok((
                Outcome {
                    changed,
                    ..Outcome::default()
                },
                loaded,
            ));
        }
        (Mode::Check | Mode::Write, _) => {}
    }
    let _held = lock_workspace(&ws.path, caps.state.path(), caps.locks)?;
    let mut loaded = load(caps.fs, ws, start, sources)?;
    let (mut outcome, result, text) = resolve_loaded(ws, &loaded, request, caps)?;
    if mode == Mode::Write && outcome.changed {
        write(caps.fs, &ws.dir, &text).map_err(|error| {
            Report::one(
                Diagnostic::new(
                    Code::NoWorkspace,
                    format!(
                        "the workspace cannot be written: `{}`: {error}",
                        ws.path.join(LOCK).display()
                    ),
                )
                .help(format!(
                    "make `{}` a directory you may write",
                    ws.path.display()
                )),
            )
        })?;
        outcome.written = true;
        if ws.kind == workspace::Kind::Project
            && matches!(request, Request::UpdateAll | Request::Update(_))
        {
            outcome.changed_environments = gripsack_manifest::resolve::changed_environments(
                &loaded.manifest,
                &loaded.lock,
                &result,
            );
        }
        loaded.lock = result;
        loaded.lock_text = Some(text);
    }
    Ok((outcome, loaded))
}

/// The lock's name while it is being written.
const TEMPORARY: &str = "gripsack.lock.tmp";

/// Write the lock: a temporary file beside it, synced, then renamed over
/// it, so a reader sees the old lock or the new one and never a part.
pub(crate) fn write<F: Fs>(fs: &F, dir: &F::Dir, text: &str) -> io::Result<()> {
    let temporary = Name::new(TEMPORARY)?;
    match fs.unlink(dir, &temporary) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        Ok(()) | Err(_) => {}
    }
    let mut file = fs.create_file(dir, &temporary, Permissions::new(0o644))?;
    fs.write(&mut file, text.as_bytes())?;
    fs.sync_file(&file)?;
    fs.rename(dir, &temporary, dir, &Name::new(LOCK)?)?;
    fs.sync_dir(dir)
}

/// One tool to resolve.
struct Job<'a, F: Fs, N, S, P, L> {
    caps: &'a LockCaps<'a, F, N, S, P, L>,
    ws: &'a Workspace<F::Dir>,
    manifest: &'a Manifest,
    previous_packages: &'a [lockfile::Package],
    name: &'a ToolName,
    tool: &'a Spanned<Tool>,
}

type Listing = Result<Vec<Release>, ListError>;

enum Remote<'a> {
    Github(
        Repository<'a>,
        Option<ScopedJoinHandle<'a, (Listing, Option<Duration>)>>,
        // The pages of the release list one lookup may ask for at once.
        usize,
    ),
    Url(&'a HttpsUrl),
}

enum Input<'a> {
    Asset(Remote<'a>),
    Parts(&'a model::Map<RelPath, HttpsUrl>),
    Git(&'a str),
    Path(&'a RelPath),
    Conda(&'a str),
}

/// The selected release and the private output of its worker. Neither is a pin yet.
struct PreparedPin<D> {
    staged: Staged<D>,
    url: HttpsUrl,
    asset_id: Option<u64>,
    version: String,
    detail: String,
    alternatives: Option<Vec<String>>,
    held: Option<Held>,
}

type TimedPin<D> = (
    Vec<(&'static str, Duration)>,
    Result<PreparedPin<D>, Diagnostic>,
);

enum Pending<'s, D> {
    Worker(ScopedJoinHandle<'s, TimedPin<D>>),
    Inline(TimedPin<D>),
    Failed(Diagnostic),
    Git(&'s str),
    Path(&'s RelPath),
    Conda(&'s str),
    Parts(&'s model::Map<RelPath, HttpsUrl>),
}

struct Pinning<'a, F: Fs, N, P> {
    caps: FetchCaps<'a, F, N, P>,
    path: &'a Path,
    manifest: &'a Manifest,
    name: &'a ToolName,
    tool: &'a Spanned<Tool>,
    progress: Progress<'a>,
}

/// What a download is asked from.
struct Asked<'a> {
    /// Upstream's URL: what the lock records and what names a bare file.
    upstream: &'a str,
    /// The URL that is requested: `upstream` or an API route, through the
    /// mirrors.
    url: String,
    /// The mirror rule that routed it, when one did.
    via: Option<Via>,
    /// Ask for the resource's bytes (an API's asset route).
    bytes: bool,
    /// The tool's `host`, when it is on another GitHub.
    host: Option<&'a str>,
    /// The digest the release API reports for the asset.
    expected: Option<store::Sha256>,
}

/// A tree in `staging/` with what was read from it.
struct Staged<D> {
    staged: object::Staged<D>,
    /// The entries of the tree as it was unpacked, before `strip`.
    entries: Vec<Entry>,
    strip: usize,
    payload: Payload,
    /// The digest of the download; none for a working tree.
    sha256: Option<store::Sha256>,
}

/// A tree that was published.
struct Published {
    tree: store::Sha256,
    sha256: Option<store::Sha256>,
    strip: usize,
    bin: Commands,
    needs: Needs,
}

fn parts(version: (u32, u32)) -> [u64; 2] {
    [u64::from(version.0), u64::from(version.1)]
}

fn dotted(parts: &[u64]) -> String {
    let text: Vec<String> = parts.iter().map(u64::to_string).collect();
    text.join(".")
}

fn manifest_digest(digest: store::Sha256) -> names::Sha256 {
    names::Sha256::from_bytes(*digest.as_bytes())
}

/// The most glibc the programs need, as the lock writes it.
fn needed_glibc(needs: &Needs) -> Option<Version> {
    match needs.glibc.as_slice() {
        [major, minor, ..] => Version::new(&format!("{major}.{minor}")).ok(),
        _ => None,
    }
}

fn listed(paths: &[String]) -> String {
    let quoted: Vec<String> = paths.iter().map(|path| format!("`{path}`")).collect();
    quoted.join(" or ")
}

impl<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks> Job<'_, F, N, S, P, L> {
    fn task(&self) -> crate::progress::Task<'_> {
        self.caps.progress.task(self.name.as_str())
    }

    fn span(&self) -> Span {
        self.tool.span
    }

    fn refuse(&self, code: Code, message: impl std::fmt::Display) -> Diagnostic {
        Diagnostic::new(code, format!("`{}`: {message}", self.name)).at(self.span())
    }

    fn bounds(&self) -> NetLimits {
        NetLimits {
            bytes: self.caps.limits.download_bytes.get(),
            time: self.caps.time,
        }
    }

    fn start<'scope, 'env: 'scope>(
        &'env self,
        scope: &'scope Scope<'scope, 'env>,
        parallel: bool,
        width: usize,
    ) -> Input<'scope> {
        match &self.tool.value.source {
            Source::Github { host, owner, repo } => {
                let repository = Repository {
                    host: host.as_ref(),
                    owner,
                    repo,
                };
                let clock = self.caps.progress.clock();
                let worker = if parallel {
                    let (net, mirrors, bounds) = (self.caps.net, self.caps.mirrors, self.bounds());
                    // If the OS declines a thread, perform the same first
                    // request inline when this tool reaches the queue head.
                    std::thread::Builder::new()
                        .spawn_scoped(scope, move || {
                            let start = clock.map(|c| (c, c.now()));
                            let listing = repository.list(net, mirrors, bounds, width);
                            (listing, start.map(|(c, t)| c.now().saturating_sub(t)))
                        })
                        .ok()
                } else {
                    None
                };
                Input::Asset(Remote::Github(repository, worker, width))
            }
            Source::Url(url) => Input::Asset(Remote::Url(url)),
            Source::UrlParts(parts) => Input::Parts(parts),
            Source::Git { url } => Input::Git(url.as_str()),
            Source::Path(path) => Input::Path(path),
            Source::Conda { package } => Input::Conda(package.as_str()),
        }
    }

    fn submit<'s, 'env: 's>(
        &'env self,
        scope: &'s Scope<'s, 'env>,
        input: Input<'s>,
        parallel: bool,
    ) -> Pending<'s, F::Dir> {
        let remote = match input {
            Input::Git(url) => return Pending::Git(url),
            Input::Path(path) => return Pending::Path(path),
            Input::Conda(package) => return Pending::Conda(package),
            Input::Parts(parts) => return Pending::Parts(parts),
            Input::Asset(remote) => remote,
        };
        let caps = FetchCaps {
            fs: self.caps.fs,
            net: self.caps.net,
            spool: self.caps.spool,
            home: self.caps.state.home(),
            mirrors: self.caps.mirrors,
            time: self.caps.time,
            limits: self.caps.limits,
        };
        let (path, manifest, name, tool, clock) = (
            self.caps.state.path(),
            self.manifest,
            self.name,
            self.tool,
            self.caps.progress.clock(),
        );
        let work = move || {
            let times = std::cell::RefCell::new(Vec::new());
            let observe = |event: Event<'_>| {
                if let Event::Elapsed { phase, time, .. } = event {
                    times.borrow_mut().push((phase, time));
                }
            };
            let pin = Pinning {
                caps,
                path,
                manifest,
                name,
                tool,
                progress: Progress::new(&observe, clock),
            };
            let staged = match remote {
                Remote::Github(repo, worker, width) => pin.stage_listed(repo, worker, width),
                Remote::Url(url) => pin.url(url),
            };
            (times.into_inner(), staged)
        };
        if !parallel {
            return Pending::Inline(work());
        }
        match workers::start(scope, work) {
            Ok(handle) => Pending::Worker(handle),
            Err(error) => Pending::Failed(
                self.refuse(Code::DownloadFailed, error)
                    .help("retry the lock command"),
            ),
        }
    }

    fn finish(
        &self,
        pending: Pending<'_, F::Dir>,
        refusals: usize,
    ) -> Result<Option<(LockedTool, Line)>, Diagnostic> {
        let (times, pin) = match pending {
            Pending::Worker(worker) => worker.join().map_err(|_| {
                self.refuse(Code::DownloadFailed, "the pin worker stopped")
                    .help("retry the lock command")
            })?,
            Pending::Inline(result) => result,
            Pending::Failed(error) => return Err(error),
            Pending::Git(url) => return self.git(url).map(Some),
            Pending::Path(path) => {
                return self.task().during("inspect", || self.path(path)).map(Some);
            }
            Pending::Conda(package) => return self.conda(package).map(Some),
            Pending::Parts(parts) => return self.url_parts(parts, refusals),
        };
        for (phase, time) in times {
            self.caps.progress.report(Event::Elapsed {
                subject: self.name.as_str(),
                phase,
                time,
            });
        }
        let pin = pin?;
        let validated = if plan::publish_pin(refusals) {
            self.publish(pin.staged).map(Some)
        } else {
            // Keep all independent diagnostics, even after the first failure.
            let exposed = self.exposed(&pin.staged);
            object::abandon(pin.staged.staged, self.caps.state.home(), self.caps.fs);
            exposed.map(|_| None)
        };
        let done = validated.map_err(|diagnostic| {
            let Some(others) = &pin.alternatives else {
                return diagnostic;
            };
            if !matches!(diagnostic.code, Code::AssetCannotRun | Code::GlibcTooNew) {
                return diagnostic;
            }
            if others.is_empty() {
                diagnostic.note(format!(
                    "`{}` is the only asset of release `{}` for Linux x86_64",
                    pin.detail, pin.version
                ))
            } else {
                diagnostic.note(format!(
                    "`{}` was chosen; the other candidates of release `{}`: {}",
                    pin.detail,
                    pin.version,
                    others.join(", ")
                ))
            }
        })?;
        Ok(done.map(|done| {
            let platform = self.platform(Some(pin.url), pin.asset_id, &done);
            let mut line = self.line(&pin.version, pin.detail, &done.bin);
            line.held = pin.held;
            (
                self.locked(
                    pin.version,
                    self.inferred(pin.alternatives.is_some()),
                    platform,
                ),
                line,
            )
        }))
    }
}

impl<F: Fs, N: Net, P: Spool> Pinning<'_, F, N, P> {
    fn refuse(&self, code: Code, message: impl std::fmt::Display) -> Diagnostic {
        Diagnostic::new(code, format!("`{}`: {message}", self.name)).at(self.tool.span)
    }

    fn bounds(&self) -> NetLimits {
        NetLimits {
            bytes: self.caps.limits.download_bytes.get(),
            time: self.caps.time,
        }
    }
    fn task(&self) -> crate::progress::Task<'_> {
        self.progress.task(self.name.as_str())
    }
    fn stage_listed(
        &self,
        repository: Repository<'_>,
        worker: Option<ScopedJoinHandle<'_, (Listing, Option<Duration>)>>,
        width: usize,
    ) -> Result<PreparedPin<F::Dir>, Diagnostic> {
        let releases = match worker {
            Some(worker) => {
                let (listing, elapsed) = worker.join().map_err(|_| {
                    self.refuse(Code::DownloadFailed, "the GitHub lookup worker stopped")
                        .help("retry the lock command")
                })?;
                if let Some(time) = elapsed {
                    self.progress.report(crate::progress::Event::Elapsed {
                        subject: self.name.as_str(),
                        phase: "lookup",
                        time,
                    });
                }
                listing
            }
            None => self.task().during("lookup", || {
                repository.list(self.caps.net, self.caps.mirrors, self.bounds(), width)
            }),
        };
        self.github(repository, releases)
    }
}

impl<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks> Job<'_, F, N, S, P, L> {
    fn locked(&self, version: String, inferred: Vec<Fact>, platform: Platform) -> LockedTool {
        LockedTool {
            name: self.name.clone(),
            source: self.tool.value.source.clone(),
            requirement: self.tool.value.version.clone(),
            spec: spec::digest(self.manifest, self.name, &self.tool.value),
            version,
            inferred,
            channels: Vec::new(),
            platform,
            raw: None,
        }
    }

    /// The facts a download's block says were worked out.
    fn inferred(&self, asset: bool) -> Vec<Fact> {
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

    /// A working tree infers nothing but the libc of the programs it names.
    fn tree_facts(needs: &Needs) -> Vec<Fact> {
        if needs.gnu || needs.musl {
            vec![Fact::Abi]
        } else {
            Vec::new()
        }
    }

    fn launchers(&self) -> std::collections::BTreeMap<CommandName, lockfile::LockedLaunch> {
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

    fn platform(&self, url: Option<HttpsUrl>, asset_id: Option<u64>, done: &Published) -> Platform {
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

    fn line(&self, version: &str, detail: impl Into<String>, bin: &Commands) -> Line {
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
            warnings: Vec::new(),
        }
    }
}

impl<F: Fs, N: Net, P: Spool> Pinning<'_, F, N, P> {
    // ---- github: ----------------------------------------------------------

    fn github(
        &self,
        repository: Repository<'_>,
        listed: Listing,
    ) -> Result<PreparedPin<F::Dir>, Diagnostic> {
        let caps = &self.caps;
        let place = format!("{}/{}", repository.owner, repository.repo);
        let releases = listed.map_err(|error| {
                // A request the server refused says which token it carried,
                // or that it carried none and what to set (`NET-6`).
                let (said, via) = match &error {
                    ListError::Request { url, source, via } => (
                        token_help(
                            caps.net,
                            url,
                            repository.host.map(GithubHost::as_str),
                            source,
                        ),
                        via.as_ref(),
                    ),
                    ListError::Answer { .. } => (None, None),
                };
                let refused = self.refuse(
                    Code::DownloadFailed,
                    format!("the releases of `{place}` cannot be listed: {error}"),
                );
                if said.is_none() && via.is_some() {
                    return behind(refused);
                }
                refused.help(said.unwrap_or_else(|| match repository.host {
                    Some(host) => format!(
                        "check that `{host}` is reachable, and that `GH_HOST` names it and `GH_ENTERPRISE_TOKEN` holds a token for it"
                    ),
                    None => String::from(
                        "check the network and the repository's name; `GH_TOKEN` raises the API's rate limit",
                    ),
                }))
            })?;
        let release = self.release(&place, &releases)?;
        let held = self.tool.value.version.as_ref().and_then(|req| {
            let tags: Vec<version::Tag> = releases
                .iter()
                .map(|r| github::tag(&r.tag, r.prerelease))
                .collect();
            let newest_idx = version::choose(&tags, &[])?;
            let newest = releases.get(newest_idx)?;
            let newest_tag = tags.get(newest_idx)?;
            let chosen_tag = github::tag(&release.tag, release.prerelease);
            if !chosen_tag.parts.is_empty()
                && version::greater(&newest_tag.parts, &chosen_tag.parts)
            {
                Some(Held {
                    newest: newest.tag.clone(),
                    requirement: req.as_str().to_owned(),
                })
            } else {
                None
            }
        });
        let names: Vec<Vec<u8>> = release
            .assets
            .iter()
            .map(|asset| asset.name.clone().into_bytes())
            .collect();
        let asset = self.asset(release, &names)?;
        let composed = repository
            .asset(&release.tag, &asset.name)
            .and_then(|url| HttpsUrl::new(&url).ok())
            .ok_or_else(|| {
                self.refuse(
                    Code::DownloadFailed,
                    format!(
                        "the URL of `{}` in release `{}` cannot be composed",
                        asset.name, release.tag
                    ),
                )
                .help("name another asset with `asset = \"…\"`")
            })?;
        let route = match repository.host {
            None => composed.as_str().to_owned(),
            Some(_) => repository.asset_route(asset.id),
        };
        let asked = Asked {
            upstream: composed.as_str(),
            url: mirrors::routed(caps.mirrors, &route),
            via: mirrors::via(caps.mirrors, &route),
            bytes: repository.host.is_some(),
            host: repository.host.map(GithubHost::as_str),
            expected: asset.sha256,
        };
        let staged = self.download(&asked)?;
        let others: Vec<String> = candidates(&names)
            .into_iter()
            .filter(|name| *name != asset.name)
            .map(|name| format!("`{name}`"))
            .collect();
        Ok(PreparedPin {
            staged,
            url: composed,
            asset_id: repository.host.map(|_| asset.id),
            version: release.tag.clone(),
            detail: asset.name.clone(),
            alternatives: Some(others),
            held,
        })
    }

    /// The release the tool's version asks for (`E0222`).
    fn release<'r>(&self, place: &str, releases: &'r [Release]) -> Result<&'r Release, Diagnostic> {
        let requirement = self
            .tool
            .value
            .version
            .as_ref()
            .map(names::VersionReq::as_str);
        let chosen = match github::wanted(requirement) {
            Wanted::Named(name) => releases.iter().find(|release| release.tag == name),
            Wanted::Prefix(wanted) => {
                let tags: Vec<version::Tag> = releases
                    .iter()
                    .map(|release| github::tag(&release.tag, release.prerelease))
                    .collect();
                version::choose(&tags, &wanted).and_then(|index| releases.get(index))
            }
        };
        chosen.ok_or_else(|| {
            let what = match requirement {
                Some(requirement) => {
                    format!("no release of `{place}` satisfies version `{requirement}`")
                }
                None => format!("`{place}` has no release that is a version and not a pre-release"),
            };
            let newest: Vec<String> = releases
                .iter()
                .take(5)
                .map(|release| format!("`{}`", release.tag))
                .collect();
            let diagnostic = self.refuse(Code::NoRelease, what);
            if newest.is_empty() {
                diagnostic
                    .help("the repository publishes no release: use a `git:` or `url:` tool for it")
            } else {
                diagnostic
                    .note(format!("its newest releases: {}", newest.join(", ")))
                    .help("a version is the leading numbers of a release, as in `version = \"14\"`; any other text names one tag exactly")
            }
        })
    }

    /// The asset of the release the rule picks (`E0211` to `E0213`).
    fn asset<'r>(&self, release: &'r Release, names: &[Vec<u8>]) -> Result<&'r Asset, Diagnostic> {
        let tool = &self.tool.value;
        let request = match &tool.asset {
            Some(glob) => select::Request::Named(Glob {
                pattern: glob.as_str().as_bytes().to_vec(),
            }),
            None => select::Request::Infer(match self.manifest.defaults().effective_libc() {
                model::Libc::Musl => Libc::Musl,
                model::Libc::Gnu => Libc::Gnu,
            }),
        };
        let named = |indexes: &[usize]| -> String {
            let names: Vec<String> = indexes
                .iter()
                .filter_map(|index| release.assets.get(*index))
                .map(|asset| format!("`{}`", asset.name))
                .collect();
            names.join(", ")
        };
        let all: Vec<usize> = (0..release.assets.len()).collect();
        let tag = &release.tag;
        match (select::select(names, &request), &tool.asset) {
            (Pick::One(index), _) => release.assets.get(index).ok_or_else(|| {
                self.refuse(
                    Code::NoAsset,
                    format!("release `{tag}` does not have the asset the rule picked"),
                )
                .help("this is a bug in grip: please report it")
            }),
            (Pick::Many(indexes), None) => {
                let first = indexes
                    .first()
                    .and_then(|index| release.assets.get(*index))
                    .map(|asset| asset.name.clone())
                    .unwrap_or_default();
                Err(self
                    .refuse(
                        Code::AmbiguousAsset,
                        format!(
                            "release `{tag}` has {} assets for Linux x86_64 and the rule cannot rank them",
                            indexes.len()
                        ),
                    )
                    .note(format!("the candidates: {}", named(&indexes)))
                    .help(format!(
                        "name the asset in the tool's table, as in `asset = \"{first}\"`"
                    )))
            }
            (Pick::None, None) => {
                let diagnostic = self.refuse(
                    Code::NoAsset,
                    format!("release `{tag}` has no asset for Linux x86_64"),
                );
                Err(if all.is_empty() {
                    diagnostic
                        .help("the release has no assets: use another version, or a `git:` tool")
                } else {
                    diagnostic.note(format!("its assets: {}", named(&all))).help(
                        "name the asset to use with `asset = \"…\"`: a named asset is taken as it is",
                    )
                })
            }
            (Pick::Many(indexes), Some(glob)) => Err(self
                .refuse(
                    Code::AssetNotMatched,
                    format!(
                        "`asset = \"{glob}\"` matches {} assets of release `{tag}`",
                        indexes.len()
                    ),
                )
                .note(format!("it matches: {}", named(&indexes)))
                .help("write a pattern that matches exactly one asset")),
            (Pick::None, Some(glob)) => {
                let diagnostic = self.refuse(
                    Code::AssetNotMatched,
                    format!("`asset = \"{glob}\"` matches no asset of release `{tag}`"),
                );
                Err(if all.is_empty() {
                    diagnostic.help("the release has no assets: use another version")
                } else {
                    diagnostic
                        .note(format!("its assets: {}", named(&all)))
                        .help("write a pattern that matches exactly one asset")
                })
            }
        }
    }

    // ---- url: -------------------------------------------------------------

    fn url(&self, url: &HttpsUrl) -> Result<PreparedPin<F::Dir>, Diagnostic> {
        let asked = Asked {
            upstream: url.as_str(),
            url: mirrors::routed(self.caps.mirrors, url.as_str()),
            via: mirrors::via(self.caps.mirrors, url.as_str()),
            bytes: false,
            host: None,
            expected: None,
        };
        Ok(PreparedPin {
            staged: self.download(&asked)?,
            url: url.clone(),
            asset_id: None,
            detail: bare_name(url.as_str()),
            version: String::new(),
            alternatives: None,
            held: None,
        })
    }

    // ---- downloads --------------------------------------------------------

    /// download ─► hash ─► unpack into `staging/` ─► the tree rule ─► ELF
    /// facts and the host check ─► seal ─► publish.
    fn download(&self, asked: &Asked<'_>) -> Result<Staged<F::Dir>, Diagnostic> {
        self.unpacked(asked)
            .map_err(|error| self.store_refusal(&error, asked))
    }

    fn unpacked(&self, asked: &Asked<'_>) -> Result<Staged<F::Dir>, StoreError> {
        let caps = &self.caps;
        let token = bearer(asked.url.as_bytes(), caps.net.tokens());
        let answer = self.task().during("download", || {
            if asked.bytes {
                caps.net
                    .get_bytes(&asked.url, token, caps.mirrors, self.bounds())
            } else {
                caps.net.get(&asked.url, token, caps.mirrors, self.bounds())
            }
        });
        let mut body = answer.map_err(|source| StoreError::Download {
            url: asked.url.clone(),
            source,
            via: asked.via.clone().map(Box::new),
        })?;
        // Locking records the digest; when the release API reports one for
        // the asset, the two must agree.
        let sha256 = match N::prehashed_sha256(&body) {
            Some(bytes) => store::Sha256::from_bytes(bytes),
            None => sha256_of(&mut body)?,
        };
        if let Some(expected) = asked.expected
            && expected != sha256
        {
            return Err(StoreError::DownloadDigest {
                url: asked.upstream.to_owned(),
                expected,
                actual: sha256,
                via: asked.via.clone().map(Box::new),
            });
        }
        let home = caps.home;
        let staged = object::stage(home, caps.fs)?;
        let name = bare_name(asked.upstream);
        let unpacked = self
            .task()
            .during("unpack", || {
                unpack::unpack(
                    caps.fs,
                    staged.root(),
                    caps.spool,
                    &mut body,
                    &name,
                    caps.limits,
                )
            })
            .map_err(StoreError::from)
            .and_then(|payload| {
                let entries = infer::entries(caps.fs, staged.root())?;
                Ok((payload, entries))
            });
        let (payload, entries) = match unpacked {
            Ok(unpacked) => unpacked,
            Err(error) => {
                object::abandon(staged, home, caps.fs);
                return Err(error);
            }
        };
        let strip = tree::strip(&entries);
        let staged = if strip == 0 {
            staged
        } else {
            object::hoist(staged, home, caps.fs)?
        };
        Ok(Staged {
            staged,
            entries,
            strip,
            payload,
            sha256: Some(sha256),
        })
    }
}

impl<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks> Job<'_, F, N, S, P, L> {
    /// The commands, the ELF facts and the host check of a staged tree,
    /// then its place in the store. A tree that is refused is removed.
    fn publish(&self, staged: Staged<F::Dir>) -> Result<Published, Diagnostic> {
        let caps = self.caps;
        let home = &caps.state.home();
        let (bin, needs) = match self.exposed(&staged) {
            Ok(exposed) => exposed,
            Err(diagnostic) => {
                object::abandon(staged.staged, home, caps.fs);
                return Err(diagnostic);
            }
        };
        let tree = object::seal(staged.staged, None, home, caps.fs)
            .and_then(|sealed| object::publish(sealed, Area::Shared, home, caps.fs))
            .map_err(|error| self.state_refusal(&error))?;
        Ok(Published {
            tree,
            sha256: staged.sha256,
            strip: staged.strip,
            bin,
            needs,
        })
    }

    fn exposed(&self, staged: &Staged<F::Dir>) -> Result<(Commands, Needs), Diagnostic> {
        let caps = self.caps;
        let inferred = || infer::inferred(&staged.entries, staged.strip, staged.payload, self.name);
        let bin = match &self.tool.value.bin {
            None if staged.sha256.is_some() => inferred(),
            // A working tree exposes only what `bin` names.
            None => Commands::new(),
            Some(bin) => {
                infer::stated(&staged.entries, staged.strip, bin).map_err(|missing| {
                    let diagnostic = self.refuse(
                        Code::BinNotInTree,
                        format!(
                            "`bin` names `{}`, and the tree has no file {}",
                            missing.command,
                            listed(&missing.looked)
                        ),
                    );
                    let found: Vec<String> = inferred()
                        .iter()
                        .map(|(name, path)| format!("`{name}` (`{path}`)"))
                        .collect();
                    if found.is_empty() {
                        diagnostic
                            .note("the tree rule finds no command in this tree")
                            .help("give the program's path in the tree, as in `bin = [{ name = \"path/in/tree\" }]`")
                    } else {
                        diagnostic
                            .note(format!("the tree's commands: {}", found.join(", ")))
                            .help("name one of them, or give a path in the tree, as in `bin = [{ name = \"path/in/tree\" }]`")
                    }
                })?
            }
        };
        let needs = infer::needs(caps.fs, staged.staged.root(), &staged.entries, &bin)
            .map_err(|error| self.state_refusal(&StoreError::Io(error)))?
            .map_err(|foreign| self.foreign(&foreign))?;
        self.runnable(&needs)?;
        Ok((bin, needs))
    }

    fn foreign(&self, foreign: &infer::Foreign) -> Diagnostic {
        self.refuse(
            Code::AssetCannotRun,
            format!(
                "`{}` cannot run on this host: {}",
                foreign.path, foreign.why
            ),
        )
        .help("a tool's programs are built for Linux x86_64; for a release, name such an asset with `asset = \"…\"`")
    }

    /// The glibc the tool is locked for and the host checks of the machine
    /// that locks (`E0223`, `E0224`).
    fn runnable(&self, needs: &Needs) -> Result<(), Diagnostic> {
        let host = self.caps.host;
        let stated = layers::stated_glibc(self.manifest, self.name).map(|glibc| glibc.version);
        let cannot = |why: String| {
            self.refuse(
                Code::AssetCannotRun,
                format!("its programs cannot run on this host: {why}"),
            )
            .help("name another asset with `asset = \"…\"`, or lock on the machine that runs it")
        };
        if needs.musl && host.glibc().is_some() {
            return Err(cannot(String::from(
                "they are dynamically linked for musl, and this host has glibc",
            )));
        }
        match (stated, host.glibc()) {
            (Some(stated), _) => {
                let target = parts((stated.major(), stated.minor()));
                if !version::admits(&target, &needs.glibc) {
                    return Err(self
                        .refuse(
                            Code::GlibcTooNew,
                            format!(
                                "its programs need glibc {}, and the file states glibc {stated}",
                                dotted(&needs.glibc)
                            ),
                        )
                        .help(format!(
                            "name an asset built for glibc {stated} or older, or a static one, with `asset = \"…\"`; or raise the stated `glibc`"
                        )));
                }
            }
            (None, Some(found)) => {
                if !version::admits(&parts(found), &needs.glibc) {
                    return Err(cannot(format!(
                        "they need glibc {}, and this host has glibc {}.{}",
                        dotted(&needs.glibc),
                        found.0,
                        found.1
                    )));
                }
            }
            (None, None) => {
                if needs.gnu || !needs.glibc.is_empty() {
                    return Err(cannot(String::from(
                        "they are dynamically linked for glibc, and this host has none",
                    )));
                }
            }
        }
        match needs
            .libraries
            .iter()
            .find(|library| !self.host_has(library))
        {
            Some(library) => Err(cannot(format!(
                "they need `{library}` from the host, which does not have it"
            ))),
            None => Ok(()),
        }
    }

    /// Whether one of the host's library directories holds `library`.
    fn host_has(&self, library: &str) -> bool {
        let Ok(name) = Name::new(library) else {
            return false;
        };
        self.caps
            .host
            .library_directories()
            .iter()
            .any(|directory| {
                workspace::directory(self.caps.fs, directory)
                    .and_then(|(dir, _)| self.caps.fs.metadata(&dir, &name))
                    .is_ok()
            })
    }

    // ---- git: and path: ---------------------------------------------------

    /// A `url:` tool made of parts (#633; docs/spec/select.md): each part
    /// pinned as a download, the placements decided by the kernel's
    /// `parts::assemble`, the parts renamed into one tree, and that tree
    /// published as any other. No command is inferred: only `bin` exposes
    /// any. Under earlier refusals nothing is published.
    fn url_parts(
        &self,
        parts: &model::Map<RelPath, HttpsUrl>,
        refusals: usize,
    ) -> Result<Option<(LockedTool, Line)>, Diagnostic> {
        let caps = self.caps;
        let home = caps.state.home();
        let pin = Pinning {
            caps: FetchCaps {
                fs: caps.fs,
                net: caps.net,
                spool: caps.spool,
                home,
                mirrors: caps.mirrors,
                time: caps.time,
                limits: caps.limits,
            },
            path: caps.state.path(),
            manifest: self.manifest,
            name: self.name,
            tool: self.tool,
            progress: caps.progress,
        };
        let abandon = |staged: Vec<(&RelPath, &HttpsUrl, Staged<F::Dir>)>| {
            staged
                .into_iter()
                .for_each(|(_, _, part)| object::abandon(part.staged, home, caps.fs));
        };
        let mut staged: Vec<(&RelPath, &HttpsUrl, Staged<F::Dir>)> = Vec::new();
        let part_list: Vec<(&RelPath, &HttpsUrl)> = parts.iter().collect();
        if part_list.len() < 2 {
            for (path, url) in part_list {
                let asked = Asked {
                    upstream: url.as_str(),
                    url: mirrors::routed(caps.mirrors, url.as_str()),
                    via: mirrors::via(caps.mirrors, url.as_str()),
                    bytes: false,
                    host: None,
                    expected: None,
                };
                match pin.download(&asked) {
                    Ok(part) => staged.push((path, url, part)),
                    Err(diagnostic) => {
                        abandon(staged);
                        return Err(diagnostic);
                    }
                }
            }
        } else {
            let (fs, net, spool, mirrors, time, limits, state_path, manifest, name, tool) = (
                caps.fs,
                caps.net,
                caps.spool,
                caps.mirrors,
                caps.time,
                caps.limits,
                caps.state.path(),
                self.manifest,
                self.name,
                self.tool,
            );
            let mut first_err: Option<Diagnostic> = None;
            for window in part_list.chunks(workers::WINDOW) {
                let results: Vec<_> = std::thread::scope(|scope| {
                    let handles: Vec<_> = window
                        .iter()
                        .map(|&(path, url)| {
                            let asked = Asked {
                                upstream: url.as_str(),
                                url: mirrors::routed(mirrors, url.as_str()),
                                via: mirrors::via(mirrors, url.as_str()),
                                bytes: false,
                                host: None,
                                expected: None,
                            };
                            let worker = workers::start(scope, move || {
                                let local_pin = Pinning {
                                    caps: FetchCaps {
                                        fs,
                                        net,
                                        spool,
                                        home,
                                        mirrors,
                                        time,
                                        limits,
                                    },
                                    path: state_path,
                                    manifest,
                                    name,
                                    tool,
                                    progress: Progress::default(),
                                };
                                local_pin.download(&asked)
                            });
                            (path, url, worker)
                        })
                        .collect();
                    handles
                        .into_iter()
                        .map(|(path, url, handle)| {
                            let res = match handle {
                                Ok(join) => join.join().unwrap_or_else(|_| {
                                    Err(self.refuse(
                                        Code::DownloadFailed,
                                        "a part download worker panicked",
                                    ))
                                }),
                                Err(_) => {
                                    let asked = Asked {
                                        upstream: url.as_str(),
                                        url: mirrors::routed(caps.mirrors, url.as_str()),
                                        via: mirrors::via(caps.mirrors, url.as_str()),
                                        bytes: false,
                                        host: None,
                                        expected: None,
                                    };
                                    pin.download(&asked)
                                }
                            };
                            (path, url, res)
                        })
                        .collect()
                });
                for (path, url, res) in results {
                    match res {
                        Ok(part) if first_err.is_none() => staged.push((path, url, part)),
                        Ok(part) => object::abandon(part.staged, home, caps.fs),
                        Err(diag) if first_err.is_none() => first_err = Some(diag),
                        Err(_) => {}
                    }
                }
                if let Some(diagnostic) = first_err {
                    abandon(staged);
                    return Err(diagnostic);
                }
            }
        }
        // Each part's entries below its root after `strip`; a bare file is
        // one entry, at the part's path itself.
        let mut part_paths: Vec<Vec<Vec<u8>>> = Vec::new();
        let mut part_ids: std::collections::BTreeMap<Vec<u8>, u32> =
            std::collections::BTreeMap::new();
        let mut part_claims: Vec<gripsack_kernel::overlay::OverlayClaim> = Vec::new();
        let mut relative: Vec<Vec<Option<Entry>>> = Vec::new();
        let mut trees = Vec::new();
        let mut pinned = Vec::new();
        let mut unpinned = false;
        for (path, url, part) in staged {
            let components: Vec<Vec<u8>> = path
                .as_str()
                .split('/')
                .map(|component| component.as_bytes().to_vec())
                .collect();
            let entries: Vec<Option<Entry>> = match part.payload {
                Payload::Bare => part
                    .entries
                    .into_iter()
                    .take(1)
                    .map(|entry| {
                        Some(Entry {
                            path: Vec::new(),
                            kind: entry.kind,
                        })
                    })
                    .collect(),
                Payload::Archive => part
                    .entries
                    .into_iter()
                    .filter_map(|entry| {
                        let below: Vec<Vec<u8>> = entry.path.into_iter().skip(part.strip).collect();
                        (!below.is_empty()).then_some(Some(Entry {
                            path: below,
                            kind: entry.kind,
                        }))
                    })
                    .collect(),
            };
            let mut intern = |bytes: Vec<u8>| {
                if let Some(&id) = part_ids.get(&bytes) {
                    return id;
                }
                let id = u32::try_from(part_ids.len()).unwrap_or(u32::MAX);
                part_ids.insert(bytes, id);
                id
            };
            let exact: Vec<u32> = components.iter().cloned().map(&mut intern).collect();
            let folded: Vec<u32> = components
                .iter()
                .map(|bytes| intern(bytes.to_ascii_lowercase()))
                .collect();
            let payload = u32::try_from(part_paths.len()).unwrap_or(u32::MAX);
            part_paths.push(components);
            part_claims.push(gripsack_kernel::overlay::OverlayClaim {
                path: exact,
                case_key: folded,
                layer: 0,
                kind: gripsack_kernel::overlay::EntryKind::Part,
                payload,
            });
            relative.push(entries);
            let names: Result<Vec<Name>, _> = path.as_str().split('/').map(Name::new).collect();
            match names {
                Ok(names) => trees.push(object::PartTree {
                    staged: part.staged,
                    path: names,
                    bare: matches!(part.payload, Payload::Bare),
                }),
                Err(_) => object::abandon(part.staged, home, caps.fs),
            }
            // A download always records its digest; strip is 0 or 1.
            match (part.sha256, u32::try_from(part.strip)) {
                (Some(sha256), Ok(strip)) => pinned.push(lockfile::Part {
                    path: path.clone(),
                    url: url.clone(),
                    sha256: manifest_digest(sha256),
                    strip,
                }),
                (None, _) | (_, Err(_)) => unpinned = true,
            }
        }
        part_claims.sort_by(|a, b| {
            a.case_key
                .cmp(&b.case_key)
                .then_with(|| a.payload.cmp(&b.payload))
        });
        if let Err(err) = gripsack_kernel::overlay::resolve_overlay_sorted(&part_claims) {
            trees
                .into_iter()
                .for_each(|tree| object::abandon(tree.staged, home, caps.fs));
            let (i, j) = match err {
                gripsack_kernel::overlay::OverlayError::PathClash { first, second } => (
                    usize::try_from(first).unwrap_or(usize::MAX),
                    usize::try_from(second).unwrap_or(usize::MAX),
                ),
                gripsack_kernel::overlay::OverlayError::HiddenLeaf { leaf, rule } => (
                    usize::try_from(rule).unwrap_or(usize::MAX),
                    usize::try_from(leaf).unwrap_or(usize::MAX),
                ),
            };
            let path = |index: usize| {
                pinned
                    .get(index)
                    .map(|part| part.path.as_str().to_owned())
                    .unwrap_or_default()
            };
            return Err(self
                .refuse(
                    Code::DestinationClash,
                    format!(
                        "the parts `{}` and `{}` cannot share one tree",
                        path(i),
                        path(j)
                    ),
                )
                .help("give each part a path of its own, beside the others"));
        }
        if unpinned || trees.len() != pinned.len() {
            trees
                .into_iter()
                .for_each(|tree| object::abandon(tree.staged, home, caps.fs));
            return Err(self.state_refusal(&StoreError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                "a part path cannot be named in the store",
            ))));
        }
        // Entry `k` of part `i` lies at part `i`'s path followed by its own.
        let mut entries = Vec::new();
        for (part_path, part_entries) in part_paths.iter().zip(relative.iter_mut()) {
            for slot in part_entries.iter_mut() {
                if let Some(entry) = slot.take() {
                    let mut path = part_path.clone();
                    path.extend(entry.path);
                    entries.push(Entry {
                        path,
                        kind: entry.kind,
                    });
                }
            }
        }
        let assembled = object::assemble(trees, home, caps.fs)
            .map_err(|error| self.state_refusal(&StoreError::Io(error)))?;
        let staged = Staged {
            staged: assembled,
            entries,
            strip: 0,
            payload: Payload::Archive,
            sha256: None,
        };
        let done = if plan::publish_pin(refusals) {
            self.publish(staged)?
        } else {
            let exposed = self.exposed(&staged);
            object::abandon(staged.staged, home, caps.fs);
            exposed?;
            return Ok(None);
        };
        let mut platform = self.platform(None, None, &done);
        platform.parts = pinned;
        let detail = match parts.len() {
            1 => "1 part".to_owned(),
            many => format!("{many} parts"),
        };
        let line = self.line("", detail, &done.bin);
        let mut inferred = vec![Fact::Strip];
        inferred.extend(Self::tree_facts(&done.needs));
        Ok(Some((self.locked(String::new(), inferred, platform), line)))
    }

    fn git(&self, url: &str) -> Result<(LockedTool, Line), Diagnostic> {
        let caps = self.caps;
        let home = &caps.state.home();
        let runner = git::Git::new(caps.spawn, caps.host, caps.network, self.task());
        let routed = mirrors::routed(caps.mirrors, url);
        let via = mirrors::via(caps.mirrors, url);
        let failed = |error: &dyn std::fmt::Display| {
            let refused = self.refuse(
                Code::DownloadFailed,
                format!(
                    "`{url}` cannot be fetched{}: {error}",
                    Through(via.as_ref())
                ),
            );
            match via {
                Some(_) => behind(refused),
                None => refused.help("check the URL and the revision, and that `git` is installed"),
            }
        };
        let rev = match &self.tool.value.version {
            Some(rev) => rev.as_str().to_owned(),
            None => self
                .task()
                .during("lookup", || runner.head(&routed, caps.state.path()))
                .map_err(|error| failed(&error))?,
        };
        let (staged, commit) = runner
            .tree(caps.fs, caps.state.home(), caps.state.path(), &routed, &rev)
            .map_err(|error| match error {
                git::TreeError::Git(error) => failed(&error),
                git::TreeError::Io(error) => self.state_refusal(&StoreError::Io(error)),
            })?;
        let entries = match infer::entries(caps.fs, staged.root()) {
            Ok(entries) => entries,
            Err(error) => {
                object::abandon(staged, home, caps.fs);
                return Err(self.state_refusal(&StoreError::Io(error)));
            }
        };
        let done = self.publish(Staged {
            staged,
            entries,
            strip: 0,
            payload: Payload::Archive,
            sha256: None,
        })?;
        let platform = self.platform(None, None, &done);
        let line = self.line(commit.get(..12).unwrap_or(&commit), url, &done.bin);
        Ok((
            self.locked(commit, Self::tree_facts(&done.needs), platform),
            line,
        ))
    }

    fn path(&self, path: &RelPath) -> Result<(LockedTool, Line), Diagnostic> {
        let caps = self.caps;
        let unreadable = |error: &dyn std::fmt::Display| {
            self.refuse(
                Code::NoWorkspace,
                format!(
                    "the tree `{}` of the workspace cannot be read: {error}",
                    self.ws.path.join(path.as_str()).display()
                ),
            )
            .help("a `path:` tool names a directory of the workspace")
        };
        let mut held: Option<F::Dir> = None;
        for (depth, part) in path.as_str().split('/').enumerate() {
            let current = held.as_ref().unwrap_or(&self.ws.dir);
            let name = Name::new(part).map_err(|error| unreadable(&error))?;
            let metadata = caps
                .fs
                .metadata(current, &name)
                .map_err(|e| unreadable(&e))?;
            match metadata.kind {
                ObjectKind::Dir => {
                    held = Some(
                        caps.fs
                            .open_dir(current, &name)
                            .map_err(|e| unreadable(&e))?,
                    );
                }
                ObjectKind::Symlink => {
                    let mut link = self.ws.path.clone();
                    link.extend(path.as_str().split('/').take(depth.saturating_add(1)));
                    return Err(self
                        .refuse(
                            Code::NoWorkspace,
                            format!("`path:{path}` goes through symlink `{}`", link.display()),
                        )
                        .help("name the physical directory relative to the workspace in `path:`; if the tree is outside the workspace, place it inside first"));
                }
                ObjectKind::File | ObjectKind::Other => {
                    return Err(unreadable(&"not a directory"));
                }
            }
        }
        let root = held.as_ref().unwrap_or(&self.ws.dir);
        let entries = infer::entries(caps.fs, root).map_err(|error| unreadable(&error))?;
        let bin = match &self.tool.value.bin {
            None => Commands::new(),
            Some(bin) => infer::stated(&entries, 0, bin).map_err(|missing| {
                self.refuse(
                    Code::BinNotInTree,
                    format!(
                        "`bin` names `{}`, and `{path}` has no file {}",
                        missing.command,
                        listed(&missing.looked)
                    ),
                )
                .help("give the program's path in the tree, as in `bin = [{ name = \"path/in/tree\" }]`")
            })?,
        };
        let needs = infer::needs(caps.fs, root, &entries, &bin)
            .map_err(|error| unreadable(&error))?
            .map_err(|foreign| self.foreign(&foreign))?;
        self.runnable(&needs)?;
        let platform = Platform {
            bin: bin.clone(),
            launch: self.launchers(),
            glibc: needed_glibc(&needs),
            host_libraries: needs.libraries.clone(),
            ..Platform::default()
        };
        let line = self.line("", path.as_str(), &bin);
        Ok((
            self.locked(String::new(), Self::tree_facts(&needs), platform),
            line,
        ))
    }

    // ---- conda: -----------------------------------------------------------

    /// One solve by the helper, its packages brought into the store and
    /// its prefix built: the commands are found in the prefix, and the
    /// packages with a script that is not run are named (`W0308`).
    fn conda(&self, package: &str) -> Result<(LockedTool, Line), Diagnostic> {
        let caps = self.caps;
        let tool = &self.tool.value;
        let glibc = layers::stated_glibc(self.manifest, self.name)
            .map(|stated| (stated.version.major(), stated.version.minor()))
            .or_else(|| caps.host.glibc())
            .ok_or_else(|| {
                self.refuse(
                    Code::AssetCannotRun,
                    "a Conda tool is solved for a glibc, and this host has none",
                )
                .help("state the glibc of the machines that run it, as in `[defaults] glibc = \"2.28\"`")
            })?;
        let declared: Vec<&str> = tool
            .channels
            .iter()
            .map(|channel| channel.as_str())
            .collect();
        let wanted = conda::Wanted {
            package,
            version: tool.version.as_ref().map(names::VersionReq::as_str),
            with: tool.with.iter().map(|spec| spec.as_str()).collect(),
            channels: channel_urls(declared.iter().copied()),
            glibc,
        };
        let home = caps.state.home();
        let conda_caps = CondaCaps {
            task: self.task(),
            fetch: FetchCaps {
                fs: caps.fs,
                net: caps.net,
                spool: caps.spool,
                home,
                limits: caps.limits,
                time: caps.time,
                mirrors: caps.mirrors,
            },
            helper: caps.helper,
            host: caps.host,
            network: caps.network,
            state: caps.state.path(),
        };
        let solved =
            conda::solve(&wanted, &conda_caps).map_err(|error| self.conda_refusal(&error))?;
        let prefix = conda::ensure_prefix(&solved.packages, Some(&solved.helper), &conda_caps)
            .map_err(|error| self.conda_refusal(&error))?;
        let own = solved
            .packages
            .iter()
            .find(|locked| locked.name == package)
            .ok_or_else(|| {
                self.refuse(Code::CondaHelper, format!("the solve has no `{package}`"))
            })?;
        let state = |error: io::Error| self.state_refusal(&StoreError::Io(error));
        let bin = self
            .conda_commands(own, &prefix)
            .map_err(|error| match error {
                Ok(diagnostic) => diagnostic,
                Err(error) => state(error),
            })?;
        let scripts = conda::scripts(
            &solved.packages,
            self.previous_packages,
            package,
            &tool.with,
            caps.fs,
            home.store(),
        )
        .map_err(state)?;
        let mut platform = Platform {
            bin: bin.clone(),
            launch: self.launchers(),
            glibc: Version::new(&format!("{}.{}", glibc.0, glibc.1)).ok(),
            ..Platform::default()
        };
        for locked in &solved.packages {
            platform.packages.push(lockfile::Package {
                name: locked.name.clone(),
                version: locked.version.clone(),
                build: locked.build.clone(),
                url: HttpsUrl::new(&locked.url).map_err(|_| {
                    self.refuse(
                        Code::CondaHelper,
                        format!("the URL `{}` of `{}` is not one", locked.url, locked.name),
                    )
                    .help("name the channel with an `https://` URL")
                })?,
                sha256: manifest_digest(locked.sha256),
            });
        }
        let channels = if declared.is_empty() {
            String::from(crate::fetch::conda::channels::DEFAULT_CHANNEL)
        } else {
            declared.join(", ")
        };
        let count = solved.packages.len();
        let mut line = self.line(
            &own.version,
            format!(
                "{channels}, {count} package{}",
                if count == 1 { "" } else { "s" }
            ),
            &bin,
        );
        if !scripts.is_empty() {
            line.warnings.push(self.scripts_warning(&scripts));
        }
        let inferred = if tool.bin.is_none() {
            vec![Fact::Bin]
        } else {
            Vec::new()
        };
        let mut locked = self.locked(own.version.clone(), inferred, platform);
        locked.channels = tool.channels.clone();
        Ok((locked, line))
    }

    /// The commands of a Conda tool: those `bin` names, found in the
    /// prefix, else the programs its own package installs in `bin/`.
    fn conda_commands(
        &self,
        own: &LockedPackage,
        prefix: &store::Sha256,
    ) -> Result<Commands, Result<Diagnostic, io::Error>> {
        let fs = self.caps.fs;
        let store = self.caps.state.home().store();
        let Some(bin) = &self.tool.value.bin else {
            let package = fs
                .open_dir(store, &own.sha256.name().map_err(Err)?)
                .map_err(Err)?;
            let mut commands = Commands::new();
            for name in conda::commands(fs, &package).map_err(Err)? {
                if let (Ok(command), Ok(path)) = (
                    CommandName::new(&name),
                    RelPath::new(&format!("bin/{name}")),
                ) {
                    commands.insert(command, path);
                }
            }
            return Ok(commands);
        };
        let root = fs
            .open_dir(store, &prefix.name().map_err(Err)?)
            .map_err(Err)?;
        let mut commands = Commands::new();
        for entry in bin {
            let (command, looked) = match entry {
                model::Bin::Name(name) => (
                    name,
                    vec![
                        format!("bin/{name}"),
                        name.to_string(),
                        format!("usr/bin/{name}"),
                    ],
                ),
                model::Bin::Alias { name, path } => (name, vec![path.to_string()]),
                model::Bin::Launcher { .. } => continue,
            };
            let mut found = None;
            for path in &looked {
                if conda::has(fs, &root, path).map_err(Err)? {
                    found = RelPath::new(path).ok();
                    break;
                }
            }
            let Some(path) = found else {
                return Err(Ok(self
                    .refuse(
                        Code::BinNotInTree,
                        format!(
                            "`bin` names `{command}`, and the prefix has no file {}",
                            listed(&looked)
                        ),
                    )
                    .help("name a program of the tool's packages, or give its path in the prefix, as in `bin = [{ name = \"path/in/prefix\" }]`")));
            };
            commands.insert(command.clone(), path);
        }
        Ok(commands)
    }

    /// `W0308`: the packages of the solve whose scripts are not run.
    fn scripts_warning(&self, scripts: &[(String, Vec<String>)]) -> Diagnostic {
        let names: Vec<String> = scripts
            .iter()
            .map(|(name, _)| format!("`{name}`"))
            .collect();
        let mut diagnostic = self.refuse(
            Code::CondaScripts,
            match scripts.len() {
                1 => format!(
                    "the solve has a package with scripts that are not run: {}",
                    names.join(", ")
                ),
                count => format!(
                    "the solve has {count} packages with scripts that are not run: {}",
                    names.join(", ")
                ),
            },
        );
        for (name, paths) in scripts {
            let paths: Vec<String> = paths.iter().map(|path| format!("`{path}`")).collect();
            diagnostic = diagnostic.note(format!("`{name}`: {}", paths.join(", ")));
        }
        diagnostic.help(
            "a command is started without activation: give a variable it needs in `[env]`, and the prefix to a script through a `[files]` entry `{ tool = \"NAME\" }`",
        )
    }

    /// A Conda tool that was not locked, under the code of its cause.
    fn conda_refusal(&self, error: &CondaError) -> Diagnostic {
        let code = match error.code() {
            Some("E0301") => Code::DownloadDigest,
            Some("E0302") => Code::TreeDigest,
            Some("E0303") => Code::UnsafeArchive,
            Some("E0304") => Code::ArchiveLimit,
            Some("E0305") => Code::DownloadFailed,
            Some("E0306") => Code::UnsupportedArchive,
            Some("E0307") => Code::CondaHelper,
            Some(_) | None => {
                return self
                    .refuse(
                        Code::StateDirectory,
                        format!(
                            "the state directory `{}` cannot be used: {error}",
                            self.caps.state.path().display()
                        ),
                    )
                    .help("check its mode and the space left, and run the command again");
            }
        };
        let help = match error {
            CondaError::Locate(_) => format!(
                "check the network, or set `{}` to the absolute path of the `gripsack-conda` of this release",
                crate::fetch::conda::locate::VARIABLE
            ),
            CondaError::Helper(_) | CondaError::Records(_) => String::from(
                "check the tool's package, `version`, `with` and `channels`, and the network",
            ),
            CondaError::Package(_) | CondaError::Prefix(_) if code == Code::UnsafeArchive => {
                String::from(crate::fetch::conda::tool::UNSAFE_PACKAGE_HELP)
            }
            CondaError::Package(_) | CondaError::Prefix(_) => {
                String::from("run the command again; if it fails again, report it")
            }
        };
        self.refuse(code, error).help(help)
    }

    // ---- refusals ---------------------------------------------------------
}

impl<F: Fs, N: Net, P: Spool> Pinning<'_, F, N, P> {
    /// A failure of the store while a download was brought in, under the
    /// code docs/spec/store.md gives it.
    fn store_refusal(&self, error: &StoreError, asked: &Asked<'_>) -> Diagnostic {
        let upstream = asked.upstream;
        match error {
            StoreError::DownloadDigest {
                expected, actual, ..
            } => self
                .refuse(
                    Code::DownloadDigest,
                    format!(
                        "`{upstream}` has sha256 {actual}, and the release lists {expected} for it{}",
                        Through(asked.via.as_ref())
                    ),
                )
                .help("run the command again; if the two still differ, the asset was replaced after its release or changed on the way"),
            StoreError::TreeDigest { .. } => self
                .refuse(Code::TreeDigest, error)
                .help("run the command again"),
            StoreError::Download { url, source, via } => {
                let diagnostic = self.refuse(
                    Code::DownloadFailed,
                    format!(
                        "`{url}` cannot be downloaded{}: {source}",
                        Through(via.as_deref())
                    ),
                );
                if let Some(said) = token_help(self.caps.net, url, asked.host, source) {
                    diagnostic.help(said)
                } else if via.is_some() {
                    behind(diagnostic)
                } else {
                    diagnostic.help("check the network and the URL, and run the command again")
                }
            }
            StoreError::Unpack(unpack::UnpackError::UnsafeArchive { .. }) => self
                .refuse(Code::UnsafeArchive, format!("`{upstream}`: {error}"))
                .help("the archive is not unpacked: report it to its publisher"),
            StoreError::Unpack(
                unpack::UnpackError::PayloadTooLarge { .. }
                | unpack::UnpackError::TooManyEntries { .. },
            ) => self
                .refuse(Code::ArchiveLimit, format!("`{upstream}`: {error}"))
                .help("the archive is larger than a tool's may be"),
            StoreError::Unpack(
                unpack::UnpackError::Zip(_) | unpack::UnpackError::Unsupported(_),
            ) => self
                .refuse(Code::UnsupportedArchive, format!("`{upstream}`: {error}"))
                .help("tar (plain, gz, xz) and zip are unpacked: name another asset with `asset = \"…\"`"),
            StoreError::DamagedState => self
                .refuse(Code::DamagedState, error)
                .help(crate::store::DAMAGED_HELP),
            StoreError::Predates { .. } => self
                .refuse(Code::StatePredates, error)
                .help(crate::store::PREDATES_HELP),
            StoreError::Internal(_) => self
                .refuse(Code::Internal, error)
                .help(crate::store::INTERNAL_HELP),
            StoreError::Unpack(unpack::UnpackError::Io(_))
            | StoreError::StateWritable { .. }
            | StoreError::StateNotPrivate { .. }
            | StoreError::Io(_) => state_refusal(self.name,self.tool.span,self.path,error),
        }
    }
}

impl<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks> Job<'_, F, N, S, P, L> {
    fn state_refusal(&self, error: &StoreError) -> Diagnostic {
        state_refusal(self.name, self.span(), self.caps.state.path(), error)
    }
}

fn state_refusal(name: &ToolName, span: Span, path: &Path, error: &StoreError) -> Diagnostic {
    Diagnostic::new(
        Code::StateDirectory,
        format!(
            "`{name}`: the state directory `{}` cannot be used: {error}",
            path.display()
        ),
    )
    .at(span)
    .help(error.chmod().unwrap_or_else(|| {
        "check its mode and the space left, and run the command again".to_owned()
    }))
}

/// What a request that failed behind a mirror says when locking, after
/// the message that names the rule: a lock is made where upstream answers
/// (docs/spec/store.md, "Locking behind a mirror").
fn behind(diagnostic: Diagnostic) -> Diagnostic {
    diagnostic.help("lock where upstream is reachable, and use `--locked` here")
}

/// The names of a release the asset rule takes as candidates: Linux,
/// x86_64 and not a checksum, a signature or a package.
fn candidates(names: &[Vec<u8>]) -> Vec<String> {
    names
        .iter()
        .filter(|name| select::candidate(&select::classify(name)))
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect()
}
