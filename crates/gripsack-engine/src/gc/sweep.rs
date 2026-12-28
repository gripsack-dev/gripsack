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
use crate::fs_exec::{self, Slots};
use crate::port::{Fs, Name};
use crate::store::{Home, object};
use gripsack_kernel::GenerationId;
use gripsack_kernel::fs_plan;
use gripsack_kernel::publication::{self, FloorAction};
use std::io;

/// Rename `dir/name` to a free name of `staging/`, and make both renames
/// durable. Returns the name it has under `staging/`.
///
/// # Errors
///
/// What the port refuses; nothing was moved unless the rename succeeded.
pub fn retire<F: Fs>(fs: &F, home: &Home<F::Dir>, dir: &F::Dir, name: &Name) -> io::Result<Name> {
    retire_next(fs, home, dir, name, &mut (0..=u64::MAX))
}

/// The iterator belongs to the batch, not the object. Its inclusive end
/// can be used exactly once, even when it is `u64::MAX`.
pub(super) fn retire_next<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    dir: &F::Dir,
    name: &Name,
    numbers: &mut std::ops::RangeInclusive<u64>,
) -> io::Result<Name> {
    let mut next = || {
        numbers
            .next()
            .ok_or_else(|| io::Error::other("staging/ has no free name"))
    };
    let mut number = next()?;
    let target_dir = fs.open_dir(dir, name)?;
    loop {
        let to = Name::new(format!("gc-{number}"))?;
        let mut slots = Slots::new();
        let root_slot = slots.push_dir(dir)?;
        let target_slot = slots.push_dir(&target_dir)?;
        let staging_slot = slots.push_dir(home.staging())?;
        let target_name = slots.push_name(name.clone())?;
        let staging_name = slots.push_name(to.clone())?;
        let ops = fs_plan::sweep_retire_plan(
            root_slot,
            target_slot,
            target_name,
            staging_slot,
            staging_name,
            false,
        );
        match fs_exec::run(fs, &ops, &[root_slot], &mut slots) {
            Ok(()) => return Ok(to),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => number = next()?,
            Err(error) => return Err(error),
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::{FsRead, MemFs, Permissions};

    const OPEN: Permissions = Permissions::new(0o700);

    #[test]
    fn collision_then_last_name_then_exhaustion() {
        let fs = MemFs::new();
        let name = |text: &str| Name::new(text).unwrap();
        let home = crate::store::open_home(&fs, &fs.root().unwrap(), &name("state")).unwrap();
        let occupied = name(&format!("gc-{}", u64::MAX - 1));
        fs.create_dir(home.staging(), &occupied, OPEN).unwrap();
        let old = fs.metadata(home.staging(), &occupied).unwrap();
        let a = name("first");
        let b = name("second");
        fs.create_dir(home.store(), &a, OPEN).unwrap();
        fs.create_dir(home.store(), &b, Permissions::new(0o555))
            .unwrap();
        let first = fs.metadata(home.store(), &a).unwrap().object;
        let second = fs.metadata(home.store(), &b).unwrap();
        let mut numbers = (u64::MAX - 1)..=u64::MAX;
        let moved = retire_next(&fs, &home, home.store(), &a, &mut numbers).unwrap();
        assert_eq!(moved, name(&format!("gc-{}", u64::MAX)));
        assert_eq!(fs.metadata(home.staging(), &moved).unwrap().object, first);
        assert_eq!(fs.metadata(home.staging(), &occupied).unwrap(), old);
        // The last candidate was used, not wrapped or retried. A later
        // error leaves the first move intact and the second source alone.
        assert_eq!(
            retire_next(&fs, &home, home.store(), &b, &mut numbers)
                .unwrap_err()
                .to_string(),
            "staging/ has no free name"
        );
        assert_eq!(fs.metadata(home.store(), &b).unwrap(), second);
        assert_eq!(fs.metadata(home.staging(), &moved).unwrap().object, first);
    }
}
