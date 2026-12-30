//! Spec: docs/spec/authoring.md
//!
//! One file written into the workspace, atomically.

use crate::deploy::observe;
use crate::port::{Fs, Name, Permissions};
use gripsack_manifest::diag::Report;
use gripsack_manifest::names::RelPath;
use std::io;
use std::path::Path;

/// Write a single file inside the home workspace via temporary file + sync +
/// `rename_noreplace` (for `CopyIn`) or `rename` (for `Overwrite`) + sync dir.
pub(super) fn write_workspace_file<F: Fs>(
    fs: &F,
    ws_dir: &F::Dir,
    ws_path: &Path,
    ws_rel: &RelPath,
    bytes: &[u8],
    executable: bool,
    overwrite: bool,
) -> Result<(), Report> {
    write_workspace_file_io(fs, ws_dir, ws_rel, bytes, executable, overwrite)
        .map_err(|err| crate::author::write_error(ws_path, ws_rel.as_str(), &err))
}

fn write_workspace_file_io<F: Fs>(
    fs: &F,
    ws_dir: &F::Dir,
    ws_rel: &RelPath,
    bytes: &[u8],
    executable: bool,
    overwrite: bool,
) -> io::Result<()> {
    let parts: Vec<&str> = ws_rel.as_str().split('/').collect();
    let Some((leaf_str, parents)) = parts.split_last() else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty path"));
    };
    let mut current: Option<F::Dir> = None;
    for part in parents {
        let dir = current.as_ref().unwrap_or(ws_dir);
        let name = Name::new(part)?;
        match fs.open_dir(dir, &name) {
            Ok(next) => current = Some(next),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                fs.create_dir(dir, &name, Permissions::new(0o755))?;
                fs.sync_dir(dir)?;
                current = Some(fs.open_dir(dir, &name)?);
            }
            Err(err) => return Err(err),
        }
    }
    let dir = current.as_ref().unwrap_or(ws_dir);
    let leaf = Name::new(leaf_str)?;
    let tmp_name = observe::temporary(&leaf)?;
    match fs.unlink(dir, &tmp_name) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
        Ok(()) | Err(_) => {}
    }
    let mode = if executable { 0o755 } else { 0o644 };
    let mut file = fs.create_file(dir, &tmp_name, Permissions::new(mode))?;
    fs.write(&mut file, bytes)?;
    fs.set_mode(&file, Permissions::new(mode))?;
    fs.sync_file(&file)?;
    if overwrite {
        fs.rename(dir, &tmp_name, dir, &leaf)?;
    } else {
        fs.rename_noreplace(dir, &tmp_name, dir, &leaf)?;
    }
    fs.sync_dir(dir)
}
