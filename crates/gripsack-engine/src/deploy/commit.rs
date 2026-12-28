//! Spec: docs/spec/deploy.md
//!
//! The phase on disk and the commit. `pending` holds the number of the
//! generation being left (`0` for none), or for an apply the JSON that also
//! carries its consents, admissions and nonce for working names, and is
//! written under another name and renamed, so it is whole or absent; `current` is a link to
//! `generations/N`, replaced by rename. Each is synced, with the state
//! directory, before the step that relies on it (Durability): `pending`
//! before `current` is renamed, `current` before converge's first command.
use super::{Converging, DeployError, Layout, Staged};
use crate::port::{Fs, FsRead, Name, ObjectKind, Permissions};
use std::io;
use std::path::PathBuf;

pub const PENDING: &str = "pending";
pub const CURRENT: &str = "current";
/// The file under `generations/` that holds the greatest generation number
/// ever allocated. `gc` raises it before it prunes a generation, so a number
/// that was given is never given again (K6).
pub const HIGH_WATER: &str = "high-water";

const FILE: Permissions = Permissions::new(0o600);

/// The lifecycle phase, a function of `current` and `pending`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Settled {
        current: Option<u64>,
    },
    /// From `pending` (`0` for no generation) to `current`.
    Converging {
        from: u64,
        to: u64,
    },
}

fn name(text: &str) -> io::Result<Name> {
    Ok(Name::new(text)?)
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}

/// The generation `current` names.
///
/// # Errors
///
/// `InvalidData` when `current` is not a link to `generations/N`.
pub fn current<F: FsRead>(fs: &F, dir: &F::Dir) -> io::Result<Option<u64>> {
    match fs.read_link(dir, &name(CURRENT)?) {
        Ok(target) => {
            let text = target.to_string_lossy().into_owned();
            text.strip_prefix("generations/")
                .and_then(|number| number.parse().ok())
                .map(Some)
                .ok_or_else(|| invalid("`current` does not name a generation"))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The old, numeric pending file remains the common case. Directory consent
/// belongs to this particular switch, not to the reusable generation.
#[tauten::persisted]
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub(super) enum Pending {
    Number(u64),
    Capture {
        from: u64,
        to: u64,
        captures: Vec<super::retained::Request>,
        #[serde(
            default,
            skip_serializing_if = "super::generation::Admissions::is_empty"
        )]
        admissions: super::generation::Admissions,
        /// The switch's nonce, 16 hex digits: it names the working slot of
        /// every destination (`retained::planned`). An apply draws one;
        /// rollback, repair and records written before it have none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        work: Option<String>,
    },
}

pub(super) fn operation<F: FsRead>(fs: &F, dir: &F::Dir) -> io::Result<Option<Pending>> {
    match fs.read(dir, &name(PENDING)?) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The phase of the state directory `dir`.
///
/// # Errors
///
/// `E0509` when `pending` is there and `current` is not, or either cannot
/// be read.
pub fn phase<F: FsRead>(fs: &F, dir: &F::Dir) -> Result<Phase, DeployError> {
    let current = current(fs, dir)?;
    match (operation(fs, dir)?, current) {
        (None, current) => Ok(Phase::Settled { current }),
        (Some(Pending::Number(from) | Pending::Capture { from, .. }), Some(to)) => {
            Ok(Phase::Converging { from, to })
        }
        // First directory takeover cut between syncing pending and pointing
        // current: its commit explicitly identifies the complete target.
        (Some(Pending::Capture { from: 0, to, .. }), None) => Ok(Phase::Converging { from: 0, to }),
        (Some(_), None) => Err(DeployError::Io(invalid(
            "`pending` is there and `current` is not",
        ))),
    }
}

/// Every generation number under `generations/`, ascending.
///
/// # Errors
///
/// What the port refuses.
pub fn numbers<F: FsRead>(fs: &F, generations: &F::Dir) -> io::Result<Vec<u64>> {
    let mut numbers: Vec<u64> = fs
        .read_dir(generations)?
        .iter()
        .filter_map(|entry| entry.as_os_str().to_str()?.parse().ok())
        .collect();
    numbers.sort_unstable();
    Ok(numbers)
}

/// The floor `generations/high-water` holds, if it is there.
///
/// # Errors
///
/// `InvalidData` when it is not a number; what the port refuses.
pub fn floor<F: FsRead>(fs: &F, generations: &F::Dir) -> io::Result<Option<u64>> {
    match fs.read(generations, &name(HIGH_WATER)?) {
        Ok(bytes) => String::from_utf8_lossy(&bytes)
            .trim()
            .parse()
            .map(Some)
            .map_err(|_| invalid("`high-water` is not a generation number")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Replace `dir/target` by a file holding `bytes`, `0600`: written under
/// `target.new`, synced, renamed, and the directory synced.
///
/// # Errors
///
/// What the port refuses.
pub fn replace<F: Fs>(fs: &F, dir: &F::Dir, target: &str, bytes: &[u8]) -> io::Result<()> {
    put(fs, dir, target, bytes)?;
    fs.sync_dir(dir)
}

/// [`replace`] without the sync of the directory: the caller syncs it once
/// after the last file it put there.
///
/// # Errors
///
/// What the port refuses.
pub fn put<F: Fs>(fs: &F, dir: &F::Dir, target: &str, bytes: &[u8]) -> io::Result<()> {
    let fresh = name(&format!("{target}.new"))?;
    match fs.unlink(dir, &fresh) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut file = fs.create_file(dir, &fresh, FILE)?;
    fs.write(&mut file, bytes)?;
    fs.set_mode(&file, FILE)?;
    fs.sync_file(&file)?;
    fs.rename(dir, &fresh, dir, &name(target)?)
}

/// Write `pending` as `number`, whole, and sync it.
///
/// # Errors
///
/// What the port refuses.
pub fn write_pending<F: Fs>(fs: &F, dir: &F::Dir, number: u64) -> io::Result<()> {
    replace(fs, dir, PENDING, format!("{number}\n").as_bytes())
}

/// Point `current` at `generations/N` by rename, and sync the directory.
pub(super) fn point<F: Fs>(fs: &F, dir: &F::Dir, number: u64) -> io::Result<()> {
    let fresh = name("current.new")?;
    match fs.metadata(dir, &fresh) {
        Ok(meta) if meta.kind != ObjectKind::Dir => fs.unlink(dir, &fresh)?,
        Ok(_) => return Err(invalid("`current.new` is a directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs.symlink(dir, &fresh, &PathBuf::from(format!("generations/{number}")))?;
    fs.rename(dir, &fresh, dir, &name(CURRENT)?)?;
    fs.sync_dir(dir)
}

/// Write `pending` as the generation being left, then rename `current` to
/// the one being entered.
///
/// # Errors
///
/// What the port refuses. Before `current` is renamed the phase is still
/// settled on the old generation; after, the next command converges.
pub fn switch<F: Fs>(
    fs: &F,
    layout: &Layout<F::Dir>,
    from: Option<u64>,
    to: u64,
) -> Result<Converging, DeployError> {
    let from = from.unwrap_or(0);
    write_pending(fs, &layout.dir, from)?;
    point(fs, &layout.dir, to)?;
    Ok(Converging {
        from,
        to,
        recovered: false,
    })
}

/// `Staged(N)` → Converging: `pending`, then `current`.
///
/// # Errors
///
/// What the port refuses.
pub fn commit<F: Fs>(
    staged: Staged,
    fs: &F,
    layout: &Layout<F::Dir>,
) -> Result<Converging, DeployError> {
    let work = format!("{:016x}", fs.scratch_nonce()?);
    let from = staged.from.unwrap_or(0);
    let to = staged.to;
    let pending = Pending::Capture {
        from,
        to,
        captures: staged.captures,
        admissions: staged.admissions,
        work: Some(work),
    };
    replace(
        fs,
        &layout.dir,
        PENDING,
        &serde_json::to_vec(&pending).map_err(io::Error::other)?,
    )?;
    point(fs, &layout.dir, to)?;
    Ok(Converging {
        from,
        to,
        recovered: false,
    })
}

/// The repair of an equal manifest: `pending` as `0`, so converge runs as
/// from no generation (D-0038).
///
/// # Errors
///
/// What the port refuses.
pub fn repair<F: Fs>(
    fs: &F,
    layout: &Layout<F::Dir>,
    current: u64,
) -> Result<Converging, DeployError> {
    write_pending(fs, &layout.dir, 0)?;
    Ok(Converging {
        from: 0,
        to: current,
        recovered: false,
    })
}
