//! Spec: docs/spec/deploy.md
//!
//! The hooks of the current generation. A hook's disposition is decided by
//! `gripsack_kernel::inputs::decide_due` over its retained `format: 2` atom
//! receipt in `hooks/NAME` (or a pre-1.3 64-hex legacy receipt) and any
//! predecessor failures in this run (`HOOK-8`, `#795`). Every `apply`,
//! `rollback` and recovery ends with the due hooks, in scheduled topological
//! order, after `pending` is removed: the record is removed, and the removal
//! synced, before the hook starts, and a `format: 2` atom receipt is written
//! when the hook exits 0, so a hook that failed or was cut short runs again
//! (D-0038). A hook whose predecessor failed in the run is blocked (leaving
//! its receipt untouched) while unrelated hooks still run. A hook that cannot
//! start has failed like any other (`E0505`); the generation stands.
use super::generation::{AtomKind, AtomSummary, Generation, Hook};
use super::{DeployCaps, DeployError, Settled, commit, layout, read_generation};
use crate::port::{Fs, FsRead, Launch, Name, Spawn};
use crate::progress::Progress;
use crate::session::PATH;
use crate::store::Sha256;
use gripsack_kernel::inputs::{self, AtomDiff, DiffOp, DueReason, HookDisposition, HookRecord};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io;

/// Current on-disk format of `hooks/NAME` receipts (`#795`, `#815`).
const RECEIPT_FORMAT: u32 = 2;

#[tauten::persisted]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Receipt {
    format: u32,
    digest: Sha256,
    #[serde(default)]
    atoms: Vec<AtomSummary>,
}

/// One changed input atom between a recorded receipt and a planned hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtomChange {
    pub kind: AtomKind,
    pub key: String,
    pub op: DiffOp,
}

impl AtomChange {
    fn from_kernel(diff: &AtomDiff) -> Self {
        Self {
            kind: AtomKind::from_kernel(diff.kind),
            key: String::from_utf8_lossy(&diff.key).into_owned(),
            op: diff.op,
        }
    }
}

/// Why a hook is due (`#795`, `#815`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookDueReason {
    /// A repair convergence runs every hook of the generation.
    Repair,
    /// No prior receipt stands for this hook.
    Unrecorded,
    /// One or more canonical input atoms changed since the recorded receipt.
    Changed(Vec<AtomChange>),
}

/// A hook that is due, with its exact per-input reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueHook {
    pub name: String,
    pub reason: HookDueReason,
}

/// A hook that did not exit 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    pub name: String,
    /// How it ended, and the end of what it wrote to standard error.
    pub why: String,
}

/// A hook skipped because a predecessor hook failed in the same run (`HOOK-8`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocked {
    pub name: String,
    pub failed_predecessor: String,
}

/// What running the due hooks did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ran {
    pub succeeded: Vec<String>,
    pub failed: Vec<Failed>,
    pub blocked: Vec<Blocked>,
}

fn read_receipt<F: FsRead>(fs: &F, dir: &F::Dir, hook: &Hook) -> io::Result<Option<HookRecord>> {
    let bytes = match fs.read(dir, &Name::new(hook.name.as_str())?) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if let Ok(receipt) = serde_json::from_slice::<Receipt>(&bytes)
        && receipt.format == RECEIPT_FORMAT
    {
        return Ok(Some(HookRecord {
            digest: *receipt.digest.as_bytes(),
            atoms: receipt.atoms.iter().map(AtomSummary::kernel).collect(),
        }));
    }
    // Pre-1.3 legacy 64-hex receipt: treat as empty atoms so upgrading triggers
    // a clean one-time rerun without failing `E0509`.
    let trimmed = String::from_utf8_lossy(&bytes);
    if let Some(digest) = Sha256::from_hex(trimmed.trim()) {
        return Ok(Some(HookRecord {
            digest: *digest.as_bytes(),
            atoms: Vec::new(),
        }));
    }
    Ok(None)
}

#[tauten::pure]
fn encode_receipt(hook: &Hook) -> Vec<u8> {
    let receipt = Receipt {
        format: RECEIPT_FORMAT,
        digest: hook.digest,
        atoms: hook.atoms.clone(),
    };
    let mut bytes = serde_json::to_vec_pretty(&receipt).unwrap_or_default();
    bytes.push(b'\n');
    bytes
}

#[tauten::pure]
fn due_reason(reason: DueReason) -> HookDueReason {
    match reason {
        DueReason::Repair => HookDueReason::Repair,
        DueReason::Unrecorded => HookDueReason::Unrecorded,
        DueReason::Changed(diffs) => {
            HookDueReason::Changed(diffs.iter().map(AtomChange::from_kernel).collect())
        }
    }
}

/// The hooks of `generation` that are due, in scheduled execution order, with
/// exact per-input reasons from `kernel::inputs::decide_due`.
///
/// # Errors
///
/// What the port refuses.
pub fn due<F: FsRead>(fs: &F, dir: &F::Dir, generation: &Generation) -> io::Result<Vec<DueHook>> {
    let mut out = Vec::new();
    for hook in &generation.hooks {
        let recorded = read_receipt(fs, dir, hook)?;
        let target = hook.record();
        match inputs::decide_due(recorded.as_ref(), &target, false, &[], &[]) {
            HookDisposition::UpToDate | HookDisposition::Blocked { .. } => {}
            HookDisposition::Due(reason) => out.push(DueHook {
                name: hook.name.clone(),
                reason: due_reason(reason),
            }),
        }
    }
    Ok(out)
}

/// What a hook is started with: its program, the argument of its first
/// line, its script; `$HOME`, a `PATH` that has the linked commands (the
/// generation's own `commands/` when it has a command directory, #610), the
/// caller's hook variables, then the session's variables and its own.
fn launch<F: Fs, S>(
    caps: &DeployCaps<'_, F, S>,
    number: u64,
    generation: &Generation,
    hook: &Hook,
) -> Launch {
    let home = caps.home.as_os_str().to_owned();
    let commands = match generation.bin {
        None => caps.home.join(".local/bin").into_os_string(),
        Some(_) => caps
            .state
            .path()
            .join("generations")
            .join(number.to_string())
            .join("commands")
            .into_os_string(),
    };
    let mut path = OsString::from("/usr/local/bin:/usr/bin:/bin");
    if let Some(caller) = caps.host.var(PATH).filter(|value| !value.is_empty()) {
        path.push(":");
        path.push(caller);
    }
    // What the hook has without the file: the caller's value, for a variable
    // that extends it.
    let mut outside: BTreeMap<OsString, OsString> = caps
        .host
        .hook_variables()
        .map(|(name, value)| (name.into(), value.to_owned()))
        .collect();
    outside.insert("HOME".into(), home);
    outside.insert(PATH.into(), path);
    outside.insert(
        "GRIP_ENV".into(),
        generation.env.as_deref().unwrap_or("default").into(),
    );
    let mut env = outside.clone();
    for (name, value, under) in &generation.vars {
        let value: OsString = if *under {
            caps.home.join(value).into_os_string()
        } else {
            value.into()
        };
        env.insert(name.into(), value);
    }
    for (name, value) in &hook.env {
        env.insert(name.into(), value.into());
    }
    let own = |name: &str| hook.env.iter().any(|(own, _)| own == name);
    for (name, value) in generation
        .over
        .iter()
        .filter(|(name, _)| !own(name))
        .chain(&hook.over)
    {
        let key = OsStr::new(name);
        let callers = outside.get(key).map(OsString::as_os_str);
        match value.evaluate(Some(caps.home), callers) {
            Some(text) => env.insert(key.to_owned(), text),
            None => env.remove(key),
        };
    }
    let rest = env.remove(OsStr::new(PATH)).unwrap_or_default();
    let mut path = commands;
    path.push(":");
    path.push(rest);
    env.insert(PATH.into(), path);
    let mut args: Vec<OsString> = hook.argument.iter().map(OsString::from).collect();
    args.push(caps.state.path().join(&hook.script).into_os_string());
    Launch {
        program: hook.program.clone().into(),
        args,
        env: env.into_iter().collect(),
        unset: Vec::new(),
        dir: caps.home.to_path_buf(),
        input: Vec::new(),
    }
}

/// Run every hook of the current generation that is due, in scheduled order.
///
/// # Errors
///
/// `E0509` when a record cannot be removed or written. A hook that fails is
/// in [`Ran::failed`], and its dependents are in [`Ran::blocked`].
pub fn run_due<F: Fs, S: Spawn>(
    settled: &Settled,
    caps: &DeployCaps<'_, F, S>,
) -> Result<Ran, DeployError> {
    run_due_observed(settled, caps, Progress::default())
}

/// [`run_due`], reporting the wall time of each hook that runs as its
/// `hook` phase. The observation never changes what runs or what is recorded.
///
/// # Errors
///
/// As [`run_due`].
pub fn run_due_observed<F: Fs, S: Spawn>(
    settled: &Settled,
    caps: &DeployCaps<'_, F, S>,
    progress: Progress<'_>,
) -> Result<Ran, DeployError> {
    let mut ran = Ran::default();
    let Some(number) = settled.current() else {
        return Ok(ran);
    };
    let layout = layout(caps.fs, caps.state)?;
    let generation = read_generation(caps.fs, &layout.generations, number)?;
    let fs = caps.fs;
    let index_by_name: BTreeMap<&str, u32> = generation
        .hooks
        .iter()
        .enumerate()
        .filter_map(|(idx, hook)| Some((hook.name.as_str(), u32::try_from(idx).ok()?)))
        .collect();
    let mut failed_ids: Vec<u32> = Vec::new();
    for (idx, hook) in generation.hooks.iter().enumerate() {
        let cur_id = u32::try_from(idx).unwrap_or(u32::MAX);
        let required: Vec<u32> = hook
            .after
            .iter()
            .filter_map(|pred| index_by_name.get(pred.as_str()).copied())
            .collect();
        let recorded = read_receipt(fs, &layout.hooks, hook)?;
        let target = hook.record();
        match inputs::decide_due(recorded.as_ref(), &target, false, &required, &failed_ids) {
            HookDisposition::UpToDate => continue,
            HookDisposition::Blocked { failed_predecessor } => {
                let pred_name = usize::try_from(failed_predecessor)
                    .ok()
                    .and_then(|i| generation.hooks.get(i))
                    .map_or_else(String::new, |h| h.name.clone());
                ran.blocked.push(Blocked {
                    name: hook.name.clone(),
                    failed_predecessor: pred_name,
                });
                failed_ids.push(cur_id);
                continue;
            }
            HookDisposition::Due(_) => {}
        }
        let name = Name::new(hook.name.as_str()).map_err(io::Error::from)?;
        match fs.unlink(&layout.hooks, &name) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        fs.sync_dir(&layout.hooks)?;
        let outcome = progress.task(hook.name.as_str()).during("hook", || {
            caps.spawn.run(&launch(caps, number, &generation, hook))
        });
        match outcome {
            Ok(status) if status.success() => {
                commit::replace(fs, &layout.hooks, &hook.name, &encode_receipt(hook))?;
                ran.succeeded.push(hook.name.clone());
            }
            Ok(status) => {
                let how = match status.code {
                    Some(code) => format!("it exited with {code}"),
                    None => "a signal ended it".to_owned(),
                };
                let tail = String::from_utf8_lossy(&status.stderr).trim().to_owned();
                ran.failed.push(Failed {
                    name: hook.name.clone(),
                    why: if tail.is_empty() {
                        how
                    } else {
                        format!("{how}: {tail}")
                    },
                });
                failed_ids.push(cur_id);
            }
            Err(error) => {
                ran.failed.push(Failed {
                    name: hook.name.clone(),
                    why: format!("`{}` could not be started: {error}", hook.program),
                });
                failed_ids.push(cur_id);
            }
        }
    }
    Ok(ran)
}
