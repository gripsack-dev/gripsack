//! Spec: docs/spec/env.md
//!
//! Process roots (D-0010): `roots/processes/ID` lists the prepared
//! environment a process uses and its store objects, and the process holds
//! an exclusive lock on the file. The root is live exactly while the lock is
//! held: `gc` removes a root whose lock it can take. No process ID is
//! written, because a number that is reused proves nothing.
//!
//! Project roots: `roots/projects/HASH` names what one environment of a
//! workspace last prepared, so `gc` keeps its tools while the workspace's
//! `gripsack.toml` exists and declares the environment, and a later `run`
//! needs no download. `HASH` is the SHA-256 of the link-resolved workspace
//! path (D-0054), a NUL and the environment's name: one file per
//! (workspace, environment), found again by name and replaced whole, never
//! one more file per launch. Switching environments keeps both.

use super::State;
use super::prepare::Prepared;
use crate::port::{Fs, Locks, Name, Permissions};
use crate::store::Sha256;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

const FILE: Permissions = Permissions::new(0o600);

/// A root file with its lock held: what keeps an environment's objects
/// while its process lives.
#[derive(Debug)]
pub struct ProcessRoot<G> {
    name: Name,
    guard: G,
}

impl<G> ProcessRoot<G> {
    /// The root's name under `roots/processes/`.
    pub fn name(&self) -> &Name {
        &self.name
    }

    /// The lock, to pass on to the process the root is for.
    pub(super) fn into_guard(self) -> G {
        self.guard
    }
}

/// What a root file says: `env DIGEST`, then one line per store object.
pub fn text(prepared: &Prepared) -> String {
    let objects: String = prepared
        .objects
        .iter()
        .map(|object| format!("{object}\n"))
        .collect();
    format!("env {}\n{objects}", prepared.digest)
}

/// The number after the greatest one in use; a name that is not a number is
/// not ours.
fn first_candidate(names: &[Name]) -> u64 {
    names
        .iter()
        .filter_map(|name| name.as_os_str().to_str()?.parse::<u64>().ok())
        .max()
        .map_or(0, |greatest| greatest.saturating_add(1))
}

/// Create the root file of a new process, exclusively, and write it.
///
/// Process roots carry no crash-durability requirement (#864): a process root's
/// liveness depends solely on its held kernel `flock`, which power loss
/// terminates along with the process (and post-reboot `gc` unconditionally
/// reaps unlocked files in `roots/processes/`). Skipping `sync_file` and
/// `sync_dir` removes two physical disk barriers from every `grip run`.
fn write<F: Fs>(fs: &F, roots: &F::Dir, names: &[Name], text: &str) -> io::Result<Name> {
    let first = first_candidate(names);
    for number in first..=u64::MAX {
        let name = Name::new(number.to_string())?;
        match fs.create_file(roots, &name, FILE) {
            Ok(mut file) => {
                fs.write(&mut file, text.as_bytes())?;
                fs.set_mode(&file, FILE)?;
                return Ok(name);
            }
            // Another launcher took the number.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("roots/processes/ has no free name"))
}

/// Opportunistically reap unlocked dead entries when `roots/processes/` grows
/// past `REAP_THRESHOLD`, keeping directory scans O(concurrent processes)
/// without adding extra lock probes on normal runs (#864).
const REAP_THRESHOLD: usize = 32;

/// Step 3 of the launch protocol: write the root of `prepared` and take its
/// lock. The caller holds the store lock, shared, so `gc` is not reading the
/// roots between the two. `locks` are the locks whose files are the entries
/// of `roots/processes/`.
///
/// # Errors
///
/// The file cannot be created or written, or its lock cannot be taken.
pub fn pin<F: Fs, L: Locks>(
    prepared: &Prepared,
    state: &State<F::Dir>,
    fs: &F,
    locks: &L,
) -> io::Result<ProcessRoot<L::Guard>> {
    let dir = state.roots();
    let names = fs.read_dir(dir)?;
    if names.len() >= REAP_THRESHOLD {
        for stale in &names {
            if let Ok(false) = locks.held(stale) {
                let _ = fs.unlink(dir, stale);
            }
        }
    }
    let name = write(fs, dir, &names, &text(prepared))?;
    let guard = locks.exclusive(&name)?;
    Ok(ProcessRoot { name, guard })
}

/// The name of the project root of the environment `environment` of
/// `workspace`, a path without a link.
pub fn project_name(workspace: &Path, environment: &str) -> io::Result<Name> {
    let mut bytes = workspace.as_os_str().as_bytes().to_vec();
    bytes.push(0);
    bytes.extend_from_slice(environment.as_bytes());
    Ok(Name::new(Sha256::of(&bytes).to_string())?)
}

/// What a project root says: `workspace PATH`, `environment NAME`,
/// `env DIGEST`, then one line per store object, as a process root.
pub fn project_text(prepared: &Prepared, workspace: &Path) -> String {
    format!(
        "workspace {}\nenvironment {}\n{}",
        workspace.display(),
        prepared.name,
        text(prepared)
    )
}

/// Whether `name` under `roots/projects/` is a write `record` has not
/// finished: `HASH.new` and a number.
pub fn unfinished(name: &Name) -> bool {
    name.as_os_str()
        .to_str()
        .and_then(|text| text.split_once(".new"))
        .is_some_and(|(_, number)| number.bytes().all(|byte| byte.is_ascii_digit()))
}

/// Write the project root of `workspace` and `prepared`'s environment, replacing the one
/// there: under a fresh name taken by exclusive create, synced, renamed
/// over the root, and the directory synced; nothing when the root already
/// says this. Two launchers of one workspace
/// each write their own fresh file, and the last rename wins. The caller
/// holds the store lock, shared, so `gc` is not reading the roots meanwhile.
///
/// # Errors
///
/// What the port refuses.
pub fn record<F: Fs>(
    prepared: &Prepared,
    workspace: &Path,
    state: &State<F::Dir>,
    fs: &F,
) -> io::Result<()> {
    let dir = state.projects();
    let target = project_name(workspace, &prepared.name)?;
    let bytes = project_text(prepared, workspace);
    write_project_root(dir, &target, &bytes, fs)
}

/// Write a project root pinning the union of `prepared` and any prior
/// `extra_envs` / `extra_objects` (`#687`, `VIEW-1`: `Action::RootUnion`).
pub fn record_union<F: Fs>(
    prepared: &Prepared,
    extra_envs: &[Sha256],
    extra_objects: &[Sha256],
    workspace: &Path,
    state: &State<F::Dir>,
    fs: &F,
) -> io::Result<()> {
    let dir = state.projects();
    let target = project_name(workspace, &prepared.name)?;
    let mut envs = std::collections::BTreeSet::new();
    envs.insert(Sha256::from_bytes(*prepared.digest.as_bytes()));
    envs.extend(extra_envs.iter().copied());
    let mut objects = std::collections::BTreeSet::new();
    objects.extend(prepared.objects.iter().copied());
    objects.extend(extra_objects.iter().copied());
    let env_lines: String = envs.iter().map(|d| format!("env {d}\n")).collect();
    let obj_lines: String = objects.iter().map(|o| format!("{o}\n")).collect();
    let bytes = format!(
        "workspace {}\nenvironment {}\n{env_lines}{obj_lines}",
        workspace.display(),
        prepared.name,
    );
    write_project_root(dir, &target, &bytes, fs)
}

fn write_project_root<F: Fs>(dir: &F::Dir, target: &Name, bytes: &str, fs: &F) -> io::Result<()> {
    // The same root again writes nothing: an `apply` or a `run` with
    // nothing new to prepare stays without a write.
    match fs.read(dir, target) {
        Ok(there) if there == bytes.as_bytes() => return Ok(()),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    for number in 0..=u64::MAX {
        let fresh = Name::new(format!(
            "{}.new{number}",
            target.as_os_str().to_string_lossy()
        ))?;
        match fs.create_file(dir, &fresh, FILE) {
            Ok(mut file) => {
                fs.write(&mut file, bytes.as_bytes())?;
                fs.set_mode(&file, FILE)?;
                fs.sync_file(&file)?;
                fs.rename(dir, &fresh, dir, target)?;
                return fs.sync_dir(dir);
            }
            // Another launcher of this workspace is writing, or a crash
            // left the file: `gc` removes it.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("roots/projects/ has no free name"))
}
