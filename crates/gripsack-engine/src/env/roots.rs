//! Spec: docs/spec/env.md
//!
//! Process roots (D-0010): `roots/processes/ID` lists the prepared
//! environment a process uses and its store objects, and the process holds
//! an exclusive lock on the file. The root is live exactly while the lock is
//! held: `gc` removes a root whose lock it can take. No process ID is
//! written, because a number that is reused proves nothing.

use super::State;
use super::prepare::Prepared;
use crate::port::{Fs, Locks, Name, Permissions};
use std::io;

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
fn write<F: Fs>(fs: &F, roots: &F::Dir, text: &str) -> io::Result<Name> {
    let first = first_candidate(&fs.read_dir(roots)?);
    for number in first..=u64::MAX {
        let name = Name::new(number.to_string())?;
        match fs.create_file(roots, &name, FILE) {
            Ok(mut file) => {
                fs.write(&mut file, text.as_bytes())?;
                fs.set_mode(&file, FILE)?;
                fs.sync_file(&file)?;
                fs.sync_dir(roots)?;
                return Ok(name);
            }
            // Another launcher took the number.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("roots/processes/ has no free name"))
}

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
    let name = write(fs, state.roots(), &text(prepared))?;
    let guard = locks.exclusive(&name)?;
    Ok(ProcessRoot { name, guard })
}
