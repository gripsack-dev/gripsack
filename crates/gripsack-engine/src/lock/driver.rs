//! Spec: docs/spec/lock.md
//!
//! Complete or update a lock: the driver over `kernel::lock::plan`.
//!
//! [`ensure_locked`] and [`check`] take the read half of the filesystem and
//! nothing else, so `--locked` and `lock --check` cannot write or open a
//! connection (`LOCK-5`). [`ensure`] resolves the tools the plan names,
//! each against its source, and writes the lock when it changed: a tool the
//! plan keeps is not looked at, so its block stays byte for byte (`LOCK-7`).

mod block;
mod conda;
mod download;
mod job;
mod plan;
mod publish;
mod release;
mod report;
mod resolve;
mod source;
mod url_parts;

pub use plan::{Loaded, Plan, Step, load, not_settled, planned};
pub use report::{Held, Line, Outcome, PackageChange, PackageChanges, PartChange};
pub(crate) use resolve::resolve_loaded;

use crate::fetch::conda::helper::HelperProcess;
use crate::fetch::limits::FetchLimits;
use crate::port::{Fs, FsRead, Host, Locks, Name, Net, NetSettings, Permissions, Spawn, Spool};
use crate::state::home::State;
use crate::store;
use crate::workspace::{self, LOCK, Workspace};
use gripsack_kernel::lock::Action;
use gripsack_kernel::mirror::Rule;
use gripsack_manifest::diag::{Code, DeployCode, Diagnostic, Report, Sources, WorkspaceCode};
use gripsack_manifest::names::EnvName;
use plan::plan_of;
use std::io;
use std::path::Path;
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
    /// The environment in use, `None` the default: only its tools have to run
    /// on this machine (`E0223`, `LOCK-27`).
    pub environment: Option<&'a EnvName>,
    pub downloads: DownloadPolicy<'a>,
}

/// How locking downloads: where its requests are routed and what bounds one.
#[derive(Debug, Clone, Copy)]
pub struct DownloadPolicy<'a> {
    /// The download mirrors of this machine. A request is routed through
    /// them and the lock records upstream's URL (docs/spec/store.md).
    pub mirrors: &'a [Rule],
    pub limits: FetchLimits,
    /// The time one request may take, retries included.
    pub time: Duration,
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
/// answers. A pin that is only replaced is not named beside its
/// replacement. It stops after the plan, so it needs no network and writes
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
    Ok(plan_of(loaded, request)?.into_told())
}

/// `lock --check`: whether the lock already answers the file.
pub fn check<F: FsRead>(
    fs: &F,
    ws: &Workspace<F::Dir>,
    start: &Path,
    sources: &mut Sources,
) -> Result<bool, Report> {
    let loaded = load(fs, ws, start, sources)?;
    Ok(plan_of(&loaded, &Request::Complete)?.settled())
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
                    Code::Deploy(DeployCode::StateDirectory),
                    format!(
                        "the workspace's lock in `{}` cannot be taken: {error}",
                        state_path.join("locks").display()
                    ),
                )
                .help("check the state directory's mode and run the command again"),
            )
        })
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
            let changed = !plan_of(&loaded, request)?.settled();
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
                    Code::Workspace(WorkspaceCode::NoWorkspace),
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
