//! Spec: docs/spec/deploy.md
//!
//! Whether the store holds what a generation names.

use super::super::DeployError;
use super::super::generation::{Generation, Hook, Mode, Slot};
use super::locate::{located, lookup, there};
use super::publish::{EXTERNAL_KIND, external_descriptor};
use super::reasons::store_digests_in;
use crate::port::{Fs, FsRead, Name};
use crate::state::home::State;
use crate::store::{Area, Sha256, object};
use crate::workspace;
use std::io;
use std::path::Path;

/// Digests referenced under `state` by a hook's store-backed program and env.
fn hook_store_digests(state: &Path, hook: &Hook) -> Vec<Sha256> {
    let mut out = Vec::new();
    if !hook.machine && Path::new(&hook.program).starts_with(state) {
        out.extend(store_digests_in(&hook.program));
    }
    for (_, value) in &hook.env {
        if Path::new(value).starts_with(state) {
            out.extend(store_digests_in(value));
        }
    }
    out
}

/// Every object `generation` names is in the store: a rollback restores
/// exactly or does not start.
///
/// # Errors
///
/// `E0508` for the first object the store does not hold.
pub fn present<F: Fs>(
    fs: &F,
    state: &State<F::Dir>,
    generation: &Generation,
    number: u64,
) -> Result<(), DeployError> {
    let home = state.home();
    let missing = |object: Sha256| DeployError::MissingObject {
        generation: number,
        object,
    };
    let held = |object: &Sha256| -> Result<bool, DeployError> {
        Ok(object::present(object, Area::Private, home, fs)?
            || object::present(object, Area::Shared, home, fs)?)
    };
    for slot in &generation.slots {
        match (slot.mode, &slot.source) {
            (Mode::Absent | Mode::Patch, _) => {}
            (Mode::Copy | Mode::Seed, _) => {
                if !held(&slot.object)? {
                    return Err(missing(slot.object));
                }
            }
            (Mode::Whole, Some(source)) => {
                let tree = store_digests_in(source)
                    .into_iter()
                    .next()
                    .unwrap_or(slot.object);
                if !object::present(&tree, Area::Shared, home, fs)?
                    || located(fs, &state.path().join(source))?.is_none()
                {
                    return Err(missing(tree));
                }
            }
            (Mode::Link | Mode::Block, Some(source)) => {
                if located(fs, &state.path().join(source))?.is_none() {
                    return Err(missing(slot.object));
                }
            }
            (Mode::Link | Mode::Whole | Mode::Block, None) => return Err(missing(slot.object)),
        }
        if let Some(kept) = slot.displaced
            && !held(&kept.object)?
        {
            return Err(missing(kept.object));
        }
    }
    for hook in &generation.hooks {
        if located(fs, &state.path().join(&hook.script))?.is_none() {
            let object = store_digests_in(&hook.script)
                .into_iter()
                .next()
                .unwrap_or(hook.digest);
            return Err(missing(object));
        }
        for digest in hook_store_digests(state.path(), hook) {
            if !held(&digest)? {
                return Err(missing(digest));
            }
        }
    }
    Ok(())
}

/// The first object `generation` names that the store at `state` does not
/// hold, read through `FsRead` alone: what [`present`] refuses a rollback
/// for (`E0508`), asked without the right to seal anything. `grip
/// generations` says from it whether a rollback can reach a generation, and
/// `grip doctor` reports it.
///
/// # Errors
///
/// What the port refuses.
pub fn missing<F: FsRead>(
    fs: &F,
    state: &Path,
    generation: &Generation,
) -> io::Result<Option<Sha256>> {
    let store = state.join("store");
    let mut previous = None;
    for slot in &generation.slots {
        if !served(fs, state, &store, slot, &mut previous)? {
            let missing_digest = if slot.mode == Mode::Whole {
                slot.source
                    .as_deref()
                    .and_then(|src| store_digests_in(src).into_iter().next())
                    .unwrap_or(slot.object)
            } else {
                slot.object
            };
            return Ok(Some(missing_digest));
        }
        if let Some(kept) = slot.displaced {
            previous = None;
            if !held(fs, state, &kept.object)? {
                return Ok(Some(kept.object));
            }
        }
    }
    for hook in &generation.hooks {
        if !there(fs, &state.join(&hook.script))? {
            let object = store_digests_in(&hook.script)
                .into_iter()
                .next()
                .unwrap_or(hook.digest);
            return Ok(Some(object));
        }
        for digest in hook_store_digests(state, hook) {
            if !held(fs, state, &digest)? {
                return Ok(Some(digest));
            }
        }
    }
    Ok(None)
}

/// Whether `private/` or `store/` under `state` holds `object`.
fn held<F: FsRead>(fs: &F, state: &Path, object: &Sha256) -> io::Result<bool> {
    for root in ["private", "store"] {
        if located(fs, &state.join(root).join(object.to_string()))?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether what `slot` is served from is there. `previous` pins the store
/// walk for the next one-entry link.
fn served<F: FsRead>(
    fs: &F,
    state: &Path,
    store: &Path,
    slot: &Slot,
    previous: &mut Option<workspace::Reached<F::Dir>>,
) -> io::Result<bool> {
    if let Some(path) = store_link(store, slot) {
        return Ok(lookup(fs, path, |parent| {
            workspace::reach_sibling(fs, parent, previous)
        })?
        .is_some());
    }
    *previous = None;
    match (slot.mode, &slot.source) {
        (Mode::Absent | Mode::Patch, _) => Ok(true),
        (Mode::Copy | Mode::Seed, _) => held(fs, state, &slot.object),
        (Mode::Link | Mode::Whole | Mode::Block, Some(source)) => there(fs, &state.join(source)),
        (Mode::Link | Mode::Whole | Mode::Block, None) => Ok(false),
    }
}

/// Whether any deployable store object of `generation` (its slots' objects,
/// tool trees, and hook scripts/store objects, excluding `slot.displaced` user
/// originals that `apply` cannot regenerate) is absent from `store/` or
/// `private/` (`#575`).
pub(crate) fn missing_deployable<F: FsRead>(
    fs: &F,
    state: &Path,
    generation: &Generation,
) -> io::Result<bool> {
    let store = state.join("store");
    let mut previous = None;
    for slot in &generation.slots {
        if !served(fs, state, &store, slot, &mut previous)? {
            return Ok(true);
        }
    }
    for (_, tree) in &generation.tools {
        if let Some(digest) = tree
            && located(fs, &store.join(digest.to_string()))?.is_none()
        {
            return Ok(true);
        }
    }
    for hook in &generation.hooks {
        if !there(fs, &state.join(&hook.script))? {
            return Ok(true);
        }
        for digest in hook_store_digests(state, hook) {
            if !held(fs, state, &digest)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Only the exact absolute spelling of a one-entry source can share
/// the store walk. Never substitute an inferred path for the recorded one.
fn store_link<'a>(store: &Path, slot: &'a Slot) -> Option<&'a Path> {
    let path = Path::new(slot.source.as_deref()?);
    if slot.mode != Mode::Link || !path.is_absolute() {
        return None;
    }
    let expected = store.join(slot.object.to_string()).join(path.file_name()?);
    (path.as_os_str() == expected.as_os_str()).then_some(path)
}

/// The descriptor of an external link is in the store, is the object the
/// slot names, and holds exactly `target`: a generation is never served
/// from a digest read as a path, nor from a descriptor that disagrees with
/// its record (#613). Only the descriptor is read, never the target.
///
/// # Errors
///
/// `InvalidData` for a descriptor that is missing, corrupt or another's.
pub fn described<F: FsRead>(fs: &F, state: &Path, slot: &Slot, target: &str) -> io::Result<()> {
    let refused = |why: &str| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "the link of `{}` to `{target}` is not served: {why}",
                slot.destination
            ),
        )
    };
    let expected = state.join("store").join(slot.object.to_string());
    if slot.source.as_deref() != Some(expected.to_string_lossy().as_ref())
        || external_descriptor(target) != slot.object
    {
        return Err(refused("its record does not name its descriptor"));
    }
    let mut reached = workspace::reach(fs, &expected)
        .map_err(|_| refused("its descriptor is not in the store"))?;
    let dir = reached
        .dirs
        .pop()
        .ok_or_else(|| refused("its descriptor is not in the store"))?;
    let read = |name: &str| -> io::Result<Vec<u8>> { fs.read(&dir, &Name::new(name)?) };
    if crate::store::tree::digest(fs, &dir)? != slot.object
        || read("kind")? != EXTERNAL_KIND
        || read("target")? != target.as_bytes()
    {
        return Err(refused("its descriptor is corrupt"));
    }
    Ok(())
}
