//! Spec: docs/spec/gc.md
//!
//! Step 4 of the protocol: what the plan lists leaves its name by one
//! rename into `staging/`, and only then is removed. An object's root gets
//! its owner's write bit back first: a directory moves to another parent
//! only while its owner may write it. Both directories are synced before
//! anything below the moved name is removed, so no crash leaves a
//! half-removed tree under an object's or a generation's name (`GC-5`).
//! What is under `staging/` then goes by `store::object::sweep`, the one
//! recovery runs (D-0076), so the two agree on what `staging/` may lose.
use crate::deploy::commit;
use crate::port::{Fs, Name, Permissions};
use crate::store::{Home, object};
use gripsack_kernel::GenerationId;
use gripsack_kernel::publication::{self, FloorAction};
use std::io;

/// The owner may write and enter, nobody else: what a tree needs to be
/// moved and emptied.
const OPEN: Permissions = Permissions::new(0o700);

/// Rename `dir/name` to a free name of `staging/`, and make both renames
/// durable. Returns the name it has under `staging/`.
///
/// # Errors
///
/// What the port refuses; nothing was moved unless the rename succeeded.
pub fn retire<F: Fs>(fs: &F, home: &Home<F::Dir>, dir: &F::Dir, name: &Name) -> io::Result<Name> {
    fs.set_dir_mode(&fs.open_dir(dir, name)?, OPEN)?;
    for number in 0..=u64::MAX {
        let to = Name::new(format!("gc-{number}"))?;
        match fs.rename_noreplace(dir, name, home.staging(), &to) {
            Ok(()) => {
                fs.sync_dir(dir)?;
                fs.sync_dir(home.staging())?;
                return Ok(to);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("staging/ has no free name"))
}

/// Remove `staging/name`, which this process put there, and sync
/// `staging/`. For a caller that does not hold the store lock alone: it
/// leaves every other name of `staging/` to whoever made it.
///
/// # Errors
///
/// What the port refuses; what is left is swept by the next recovery.
pub fn discard<F: Fs>(fs: &F, home: &Home<F::Dir>, name: &Name) -> io::Result<()> {
    object::unseal(fs, &fs.open_dir(home.staging(), name)?)?;
    fs.remove_tree(home.staging(), name)?;
    fs.sync_dir(home.staging())
}

/// Before a generation is pruned: raise the floor to the newest generation
/// on disk as `publication::floor_action` says, so a number that was ever
/// given is never given again (K6).
///
/// # Errors
///
/// What the port refuses.
pub fn keep_floor<F: Fs>(fs: &F, generations: &F::Dir, newest: Option<u64>) -> io::Result<()> {
    let observed = commit::floor(fs, generations)?.map(GenerationId::new);
    match publication::floor_action(observed, newest.map(GenerationId::new)) {
        FloorAction::Raise(floor) => commit::replace(
            fs,
            generations,
            commit::HIGH_WATER,
            format!("{}\n", floor.value()).as_bytes(),
        ),
        // Written by `replace`, which syncs: it is durable as it is.
        FloorAction::Seal | FloorAction::Nothing => Ok(()),
    }
}
