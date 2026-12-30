//! Spec: docs/spec/deploy.md
//!
//! Owner-private receipts and read-only inspection of public names. A receipt
//! describes an operation, not a right to remove the current occupant.
use super::commit;
use super::generation::Generation;
use super::interpret::Record;
use super::observe::{self, Directories, Place};
use crate::port::{Fs, FsRead, Name};
use crate::store::Sha256;
use crate::workspace;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

pub(super) const DIRECTORY: &str = "captures";

/// Consent belongs to this commit, not to an entry that rollback may reenter.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Request {
    pub source: PathBuf,
    pub archive: Record,
}

#[tauten::persisted]
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "lowercase")]
pub(super) enum Receipt {
    Work {
        destination: String,
        aside: PathBuf,
    },
    Planned {
        source: PathBuf,
        aside: PathBuf,
        archive: PathBuf,
    },
    Retained {
        source: PathBuf,
        aside: PathBuf,
        archive: PathBuf,
    },
}

pub(super) fn key(generation: u64, destination: &str) -> String {
    format!("{generation}-{}", Sha256::of(destination.as_bytes()))
}

pub(super) fn read<F: FsRead>(fs: &F, dir: &F::Dir, key: &Name) -> io::Result<Option<Receipt>> {
    match fs.read(dir, key) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn save<F: Fs>(fs: &F, dir: &F::Dir, key: &str, receipt: &Receipt) -> io::Result<()> {
    commit::replace(
        fs,
        dir,
        key,
        &serde_json::to_vec(receipt).map_err(io::Error::other)?,
    )
}

pub(super) fn present<F: FsRead>(fs: &F, dir: &F::Dir, name: &Name) -> io::Result<bool> {
    match fs.metadata(dir, name) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// For a working slot this check avoids ordinary collisions; exclusive create
/// or NOREPLACE is the authoritative check. Never clear even a broken link.
pub(super) fn fresh<F: Fs>(
    fs: &F,
    dir: &F::Dir,
    generation: u64,
    destination: &Name,
) -> io::Result<Name> {
    for _ in 0..64 {
        let name = Name::new(format!(
            "gripsack-kept-{generation}-{:016x}",
            fs.scratch_nonce()?
        ))?;
        if name != *destination && !present(fs, dir, &name)? {
            return Ok(name);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no vacant visible backup name",
    ))
}

/// The working name a switch plans for `destination` (D-0107): the first
/// sixteen hex digits of the SHA-256 of the nonce's text, a zero byte and the
/// destination's path, in today's `gripsack-kept-TO-HEX` form.
pub fn planned(work: &str, to: u64, destination: &str) -> io::Result<Name> {
    let mut bytes = work.as_bytes().to_vec();
    bytes.push(0);
    bytes.extend_from_slice(destination.as_bytes());
    let digest = Sha256::of(&bytes).to_string();
    let head = digest.get(..16).ok_or(io::ErrorKind::InvalidData)?;
    Ok(Name::new(format!("gripsack-kept-{to}-{head}"))?)
}

/// The receipt of a working path: one key for the path, whoever saves it.
pub(super) fn work_key(aside: &Path) -> String {
    format!("work-{}", Sha256::of(aside.as_os_str().as_encoded_bytes()))
}

/// Reported to the user when an operation must not be repeated.
#[derive(Debug, thiserror::Error)]
#[error("capture at `{}` was not retried; inspect the source and the planned path `{}` before moving anything by hand", source_path.display(), aside.display())]
pub struct Inspect {
    pub(super) source_path: PathBuf,
    pub(super) aside: PathBuf,
}

/// Names observed beside destinations are inspection hints, not ownership.
pub(crate) fn beside<F: FsRead>(
    fs: &F,
    home: &Path,
    state: &Path,
    generation: &Generation,
    out: &mut BTreeMap<PathBuf, String>,
) -> io::Result<()> {
    let dirs = Directories::new(false);
    let mut scanned = std::collections::BTreeSet::new();
    for slot in &generation.slots {
        let Some(served) = slot.served() else {
            continue;
        };
        let place = Place::new(home, state, &slot.destination, &served)?;
        let (dir, parent) = match dirs.reach(fs, &place.parent) {
            Ok(Some(found)) => found,
            Ok(None) => continue,
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => continue,
            Err(error) => return Err(error),
        };
        for name in [
            &place.temporary,
            &observe::gone(&place.name)?,
            &observe::probe_name()?,
        ] {
            if present(fs, &dir, name)? {
                out.insert(parent.join(name.as_path()), slot.destination.clone());
            }
        }
        // Unjournaled probe slots and a collision at any visible allocation.
        // Do not open, follow, or enumerate any object found at such a name.
        if scanned.insert(parent.clone()) {
            let names = match fs.read_dir(&dir) {
                Ok(names) => names,
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied => continue,
                Err(error) => return Err(error),
            };
            for name in names {
                let Some(text) = name.as_os_str().to_str() else {
                    continue;
                };
                let hex = |s: &str| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit());
                let visible = text
                    .strip_prefix("gripsack-kept-")
                    .and_then(|s| s.split_once('-'))
                    .is_some_and(|(n, suffix)| n.parse::<u64>().is_ok() && hex(suffix));
                if visible || text.strip_prefix(".gripsack.").is_some_and(hex) {
                    out.entry(parent.join(name.as_path()))
                        .or_insert_with(|| parent.display().to_string());
                }
            }
        }
    }
    Ok(())
}

/// A completed directory takeover (`Receipt::Retained`) as `status` displays
/// it (#660).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Captured {
    pub source: PathBuf,
    pub aside: PathBuf,
    pub archive: PathBuf,
}

/// Retained paths split for `grip status` (#660): unfinished or unverified
/// siblings in `other`, and completed directory takeovers in `captured` so
/// they fold into one line under "Kept by gripsack".
#[derive(Debug, Default)]
pub struct StatusPaths {
    pub other: BTreeMap<PathBuf, String>,
    pub captured: Vec<Captured>,
}

/// Exact public paths that status and doctor name for manual inspection.
/// No traversal of the retained object, mode change, move, or cleanup.
///
/// # Errors
///
/// An unreadable state directory, receipt or public parent.
pub fn paths<F: FsRead>(
    fs: &F,
    home: &Path,
    state: &Path,
    generations: &[&Generation],
) -> io::Result<BTreeMap<PathBuf, String>> {
    let mut split = status_paths(fs, home, state, generations)?;
    for captured in split.captured {
        split.other.insert(
            captured.aside,
            format!(
                "Visible backup path from {}; private archive {}; the archived and captured occupants may differ. Inspect by hand",
                captured.source.display(),
                captured.archive.display()
            ),
        );
    }
    Ok(split.other)
}

/// Like [`paths`], keeping completed directory takeovers (`Receipt::Retained`)
/// separate so `grip status` can render each kept directory on one line (#660).
///
/// # Errors
///
/// An unreadable state directory, receipt or public parent.
pub fn status_paths<F: FsRead>(
    fs: &F,
    home: &Path,
    state: &Path,
    generations: &[&Generation],
) -> io::Result<StatusPaths> {
    let mut out = BTreeMap::new();
    let dirs = Directories::new(false);
    for generation in generations {
        beside(fs, home, state, generation, &mut out)?;
    }
    let (root, _) = workspace::directory(fs, state)?;
    let pending = commit::operation(fs, &root)?;
    if !generations.is_empty()
        && let Some(from) = pending.as_ref().map(|p| match p {
            commit::Pending::Number(n) | commit::Pending::Capture { from: n, .. } => *n,
        })
        && from != 0
    {
        let dir = fs.open_dir(&root, &Name::new("generations")?)?;
        let previous = super::read_generation(fs, &dir, from).map_err(io::Error::other)?;
        beside(fs, home, state, &previous, &mut out)?;
    }
    let named = match &pending {
        Some(commit::Pending::Capture {
            from,
            to,
            work: Some(work),
            ..
        }) => {
            let switch = Planning {
                from: *from,
                to: *to,
                work,
            };
            planned_paths(fs, &dirs, &root, home, state, switch)?
        }
        _ => BTreeMap::new(),
    };
    for destination in out.values_mut() {
        *destination = format!("Unverified sibling beside {destination}; inspect by hand");
    }
    out.extend(named);
    let captured = receipt_paths(fs, &dirs, &root, &mut out)?;
    Ok(StatusPaths {
        other: out,
        captured,
    })
}

/// The pending switch whose working names were planned.
struct Planning<'a> {
    from: u64,
    to: u64,
    work: &'a str,
}

/// The planned working names that stand beside a destination of either
/// generation of the pending switch.
fn planned_paths<F: FsRead>(
    fs: &F,
    dirs: &Directories<F::Dir>,
    root: &F::Dir,
    home: &Path,
    state: &Path,
    switch: Planning<'_>,
) -> io::Result<BTreeMap<PathBuf, String>> {
    let Planning { from, to, work } = switch;
    let mut named = BTreeMap::new();
    let dir = fs.open_dir(root, &Name::new("generations")?)?;
    let mut work_list = vec![super::read_generation(fs, &dir, to).map_err(io::Error::other)?];
    if from != 0 {
        work_list.push(super::read_generation(fs, &dir, from).map_err(io::Error::other)?);
    }
    for generation in &work_list {
        for slot in &generation.slots {
            let Some(served) = slot.served() else {
                continue;
            };
            let place = Place::new(home, state, &slot.destination, &served)?;
            let leaf = planned(work, to, &slot.destination)?;
            let (reached, parent) = match dirs.reach(fs, &place.parent) {
                Ok(Some(found)) => found,
                Ok(None) => continue,
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                    named.insert(
                        place.parent.join(leaf.as_path()),
                        format!(
                            "Cannot inspect working path beside {}; inspect by hand",
                            slot.destination
                        ),
                    );
                    continue;
                }
                Err(error) => return Err(error),
            };
            if present(fs, &reached, &leaf)? {
                named.insert(parent.join(leaf.as_path()), working_text(&slot.destination));
            }
        }
    }
    Ok(named)
}

/// Add what each receipt names to `out`, returning the completed takeovers.
fn receipt_paths<F: FsRead>(
    fs: &F,
    dirs: &Directories<F::Dir>,
    root: &F::Dir,
    out: &mut BTreeMap<PathBuf, String>,
) -> io::Result<Vec<Captured>> {
    let mut captured = Vec::new();
    let receipts = match fs.open_dir(root, &Name::new(DIRECTORY)?) {
        Ok(dir) => dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(captured),
        Err(error) => return Err(error),
    };
    for name in fs.read_dir(&receipts)? {
        if name.as_os_str().to_string_lossy().ends_with(".new") {
            continue;
        }
        match read(fs, &receipts, &name)? {
            Some(Receipt::Work { destination, aside }) => {
                work_path(fs, dirs, &destination, aside, out)?;
            }
            Some(Receipt::Planned {
                source,
                aside,
                archive,
            }) => {
                out.insert(aside, format!("Planned capture from {} (move not confirmed); archive {}; the occupants may differ. Inspect both paths by hand", source.display(), archive.display()));
            }
            Some(Receipt::Retained {
                source,
                aside,
                archive,
            }) => {
                // Remove any "Unverified sibling" entry from the sibling scan
                // above: this aside is accounted for by the completed takeover.
                out.remove(&aside);
                captured.push(Captured {
                    source,
                    aside,
                    archive,
                });
            }
            None => (),
        }
    }
    Ok(captured)
}

/// A working slot's receipt names its path while something stands there.
fn work_path<F: FsRead>(
    fs: &F,
    dirs: &Directories<F::Dir>,
    destination: &str,
    aside: PathBuf,
    out: &mut BTreeMap<PathBuf, String>,
) -> io::Result<()> {
    let parent = aside.parent().ok_or(io::ErrorKind::InvalidData)?;
    let leaf = Name::new(aside.file_name().ok_or(io::ErrorKind::InvalidData)?)?;
    match dirs.reach(fs, parent) {
        Ok(Some((dir, _))) if present(fs, &dir, &leaf)? => {
            out.insert(aside, working_text(destination));
        }
        Ok(_) => (),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            out.insert(
                aside,
                format!("Cannot inspect working path beside {destination}; inspect by hand"),
            );
        }
        Err(error) => return Err(error),
    }
    Ok(())
}

fn working_text(destination: &str) -> String {
    format!(
        "Working path beside {destination}; inspect by hand. A private archive, if recorded, may differ"
    )
}
