//! Spec: docs/spec/authoring.md
//!
//! What stands in `$HOME` and in the workspace for one candidate.

use super::discover::symlink_refusal;
use crate::deploy::generation::digest as kernel_digest;
use crate::deploy::observe;
use crate::port::{FsRead, Name, ObjectKind};
use crate::store::Sha256;
use crate::store::tree::Node;
use crate::workspace;
use gripsack_kernel::adopt::Source;
use gripsack_kernel::deploy::Live;
use gripsack_manifest::diag::{Code, CommandCode, Diagnostic};
use gripsack_manifest::names::{Destination, RelPath};
use std::io;
use std::path::Path;

/// A regular file of the user's.
pub(super) struct Regular {
    pub(super) bytes: Vec<u8>,
    pub(super) executable: bool,
    pub(super) perm: u16,
}

/// What stands at one candidate target.
pub(super) struct Found {
    pub(super) live: Live,
    /// When it is a regular file.
    pub(super) file: Option<Regular>,
}

impl Found {
    fn without_file(live: Live) -> Self {
        Self { live, file: None }
    }
}

/// Observe one candidate target in `$HOME`.
pub(super) fn observe_live_target<F: FsRead>(
    fs: &F,
    abs_path: &Path,
    dest: &Destination,
    state_path: Option<&Path>,
) -> Result<Found, Diagnostic> {
    let (Some(parent), Some(leaf)) = (abs_path.parent(), abs_path.file_name()) else {
        return Ok(Found::without_file(Live::Other));
    };
    let Ok(leaf_name) = Name::new(leaf) else {
        return Ok(Found::without_file(Live::Other));
    };
    let parent_dir = workspace::reach(fs, parent)
        .ok()
        .and_then(|mut r| r.dirs.pop())
        .ok_or_else(|| {
            Diagnostic::new(
                Code::Command(CommandCode::AdoptRefused),
                format!("`{dest}` does not exist"),
            )
        })?;
    let meta = match fs.metadata(&parent_dir, &leaf_name) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok(Found::without_file(Live::Absent));
        }
        Err(err) => {
            return Err(Diagnostic::new(
                Code::Command(CommandCode::AdoptRefused),
                format!("cannot inspect `{dest}`: {err}"),
            ));
        }
    };
    match meta.kind {
        ObjectKind::File => {
            let (file, meta) = fs
                .open_file_with_metadata(&parent_dir, &leaf_name)
                .map_err(|err| {
                    Diagnostic::new(
                        Code::Command(CommandCode::AdoptRefused),
                        format!("cannot read `{dest}`: {err}"),
                    )
                })?;
            let bytes = fs.read_file(&file).map_err(|err| {
                Diagnostic::new(
                    Code::Command(CommandCode::AdoptRefused),
                    format!("cannot read `{dest}`: {err}"),
                )
            })?;
            let executable = meta.permissions.bits() & 0o111 != 0;
            let perm = u16::try_from(meta.permissions.bits() & 0o7777).unwrap_or(0);
            let content = Sha256::of(&bytes);
            let object = kernel_digest(&observe::one(
                &leaf_name,
                Node::File {
                    executable,
                    content,
                },
            ));
            Ok(Found {
                live: Live::Node { object, perm },
                file: Some(Regular {
                    bytes,
                    executable,
                    perm,
                }),
            })
        }
        ObjectKind::Symlink => {
            // Check whether it is Gripsack's stable link into `$GRIPSACK_HOME/current/home/...`.
            let target = fs.read_link(&parent_dir, &leaf_name).map_err(|err| {
                Diagnostic::new(
                    Code::Command(CommandCode::AdoptRefused),
                    format!("cannot read symlink `{dest}`: {err}"),
                )
            })?;
            let is_stable = state_path.is_some_and(|sp| {
                dest.under_home()
                    .is_some_and(|rest| target == sp.join("current/home").join(rest))
            });
            if is_stable {
                Ok(Found::without_file(Live::Stable))
            } else {
                Err(symlink_refusal(fs, &parent_dir, &leaf_name, dest.as_str()))
            }
        }
        ObjectKind::Dir | ObjectKind::Other => Ok(Found::without_file(Live::Other)),
    }
}

/// The workspace's file at `path`, with whether it is executable; `None`
/// when nothing is there.
///
/// # Errors
///
/// When something else is there, or on the way to it.
pub(super) fn workspace_file<F: FsRead>(
    fs: &F,
    workspace: &F::Dir,
    path: &RelPath,
) -> Result<Option<(Vec<u8>, bool)>, ()> {
    let parts: Vec<&str> = path.as_str().split('/').collect();
    let (leaf, parents) = parts.split_last().ok_or(())?;
    let mut current: Option<F::Dir> = None;
    for part in parents {
        let dir = current.as_ref().unwrap_or(workspace);
        match fs.open_dir(dir, &Name::new(part).map_err(|_| ())?) {
            Ok(next) => current = Some(next),
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(()),
        }
    }
    let dir = current.as_ref().unwrap_or(workspace);
    let leaf = Name::new(leaf).map_err(|_| ())?;
    let meta = match fs.metadata(dir, &leaf) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    if meta.kind != ObjectKind::File {
        return Err(());
    }
    let bytes = fs.read(dir, &leaf).map_err(|_| ())?;
    Ok(Some((bytes, meta.permissions.bits() & 0o111 != 0)))
}

/// Compare the workspace's file at `path`, if there is one, with the file of
/// the user's.
pub(super) fn compared<F: FsRead>(
    fs: &F,
    workspace: &F::Dir,
    path: &RelPath,
    file: Option<&Regular>,
) -> Source {
    match (workspace_file(fs, workspace, path), file) {
        (Ok(None), _) => Source::Absent,
        (Ok(Some((bytes, executable))), Some(file))
            if bytes == file.bytes && executable == file.executable =>
        {
            Source::Same
        }
        (Ok(Some(_)) | Err(()), _) => Source::Other,
    }
}
