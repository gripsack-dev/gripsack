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

/// Observe one candidate target in `$HOME` as a kernel [`Live`] plus its raw
/// `(bytes, executable, perm)` when it is a regular file.
#[expect(
    clippy::type_complexity,
    reason = "private helper returning kernel Live plus optional regular-file payload"
)]
pub(super) fn observe_live_target<F: FsRead>(
    fs: &F,
    abs_path: &Path,
    dest: &Destination,
    state_path: Option<&Path>,
) -> Result<(Live, Option<(Vec<u8>, bool, u16)>), Diagnostic> {
    let (Some(parent), Some(leaf)) = (abs_path.parent(), abs_path.file_name()) else {
        return Ok((Live::Other, None));
    };
    let Ok(leaf_name) = Name::new(leaf) else {
        return Ok((Live::Other, None));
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
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok((Live::Absent, None)),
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
            Ok((Live::Node { object, perm }, Some((bytes, executable, perm))))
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
                Ok((Live::Stable, None))
            } else {
                Err(symlink_refusal(fs, &parent_dir, &leaf_name, dest.as_str()))
            }
        }
        ObjectKind::Dir | ObjectKind::Other => Ok((Live::Other, None)),
    }
}

/// Compare the existing workspace file at `ws_rel` (if any) against the live regular file.
pub(super) fn observe_workspace_source<F: FsRead>(
    fs: &F,
    ws_dir: &F::Dir,
    ws_rel: &RelPath,
    live_file: Option<&(Vec<u8>, bool, u16)>,
) -> Source {
    let parts: Vec<&str> = ws_rel.as_str().split('/').collect();
    let Some((leaf_str, parents)) = parts.split_last() else {
        return Source::Other;
    };
    let mut current: Option<F::Dir> = None;
    for part in parents {
        let dir = current.as_ref().unwrap_or(ws_dir);
        let Ok(name) = Name::new(part) else {
            return Source::Other;
        };
        match fs.open_dir(dir, &name) {
            Ok(next) => current = Some(next),
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Source::Absent,
            Err(_) => return Source::Other,
        }
    }
    let dir = current.as_ref().unwrap_or(ws_dir);
    let Ok(leaf) = Name::new(leaf_str) else {
        return Source::Other;
    };
    let meta = match fs.metadata(dir, &leaf) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Source::Absent,
        Err(_) => return Source::Other,
    };
    if meta.kind != ObjectKind::File {
        return Source::Other;
    }
    let Some((live_bytes, live_exec, _)) = live_file else {
        return Source::Other;
    };
    let Ok(ws_bytes) = fs.read(dir, &leaf) else {
        return Source::Other;
    };
    let ws_exec = meta.permissions.bits() & 0o111 != 0;
    if ws_bytes == *live_bytes && ws_exec == *live_exec {
        Source::Same
    } else {
        Source::Other
    }
}
