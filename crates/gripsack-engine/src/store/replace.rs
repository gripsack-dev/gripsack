//! Spec: docs/spec/store.md
//!
//! One small file of the state directory, replaced whole or not at all.

use crate::port::{Fs, Name, Permissions};
use std::io;

const FILE: Permissions = Permissions::new(0o600);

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
    let fresh = Name::new(format!("{target}.new"))?;
    match fs.unlink(dir, &fresh) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut file = fs.create_file(dir, &fresh, FILE)?;
    fs.write(&mut file, bytes)?;
    fs.set_mode(&file, FILE)?;
    fs.sync_file(&file)?;
    fs.rename(dir, &fresh, dir, &Name::new(target)?)
}
