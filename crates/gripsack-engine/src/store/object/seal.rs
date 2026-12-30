//! Spec: docs/spec/store.md
//!
//! From a staged tree to a [`Sealed`] one: hashed, checked and durable.

use super::harden::harden;
use super::{Aliases, Sealed, Staged, abandon, prefix, tree};
use crate::port::Fs;
use crate::store::{Home, Sha256, StoreError};

/// Compute the tree digest, which must be `expected` when the lock has one
/// (`E0302`), then make the tree what the store keeps: every file `0444` or
/// `0555` by its kind, every directory below the root `0555`, all of it
/// synced. A tree that is refused is removed.
pub fn seal<F: Fs>(
    staged: Staged<F::Dir>,
    expected: Option<&Sha256>,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<Sealed<F::Dir>, StoreError> {
    let result = sealed(&staged.root, expected, fs);
    finish_seal(staged, result, home, fs)
}

/// Harden a staged tree (`fchmod` + `sync_files` + `sync_dirs` + root sync)
/// and verify its precomputed tree digest without yet constructing [`Sealed`]
/// or publishing it (`#860`). The coordinator finishes with [`seal_hardened`]
/// in plan order (or [`abandon`] if an earlier step failed).
pub(crate) fn harden_staged<F: Fs>(
    staged: Staged<F::Dir>,
    actual: Sha256,
    expected: Option<&Sha256>,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<(Staged<F::Dir>, Sha256), StoreError> {
    if let Some(&expected) = expected
        && expected != actual
    {
        abandon(staged, home, fs);
        return Err(StoreError::TreeDigest {
            expected,
            actual,
            via: None,
        });
    }
    if let Err(error) = harden(fs, &staged.root).and_then(|()| fs.sync_dir(&staged.root)) {
        abandon(staged, home, fs);
        return Err(error.into());
    }
    Ok((staged, actual))
}

/// Promote a staged tree already hardened and digest-checked by
/// [`harden_staged`] into a [`Sealed`] ready for immediate publication (`#860`).
pub(crate) fn seal_hardened<D>(staged: Staged<D>, digest: Sha256) -> Sealed<D> {
    Sealed { staged, digest }
}

/// [`seal`], using a tree digest computed in-flight while unpacking so files
/// are not re-read from disk to hash them (`#860`).
pub(crate) fn seal_with_digest<F: Fs>(
    staged: Staged<F::Dir>,
    actual: Sha256,
    expected: Option<&Sha256>,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<Sealed<F::Dir>, StoreError> {
    let (staged, digest) = harden_staged(staged, actual, expected, home, fs)?;
    Ok(seal_hardened(staged, digest))
}

/// Harden a staged Conda prefix whose content tree digest (excluding
/// `conda-meta/gripsack-tree`) was computed into `tree_digest` (`#709`).
/// When no package links are admitted, hardens directly; otherwise interprets
/// the proved prefix barrier plan over the final stage.
pub(crate) fn seal_prefix<F: Fs>(
    staged: Staged<F::Dir>,
    tree_digest: Sha256,
    aliases: &Aliases,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<Sealed<F::Dir>, StoreError> {
    let result = if aliases.is_empty() {
        (|| -> Result<Sha256, StoreError> {
            harden(fs, &staged.root)?;
            fs.sync_dir(&staged.root)?;
            Ok(tree_digest)
        })()
    } else {
        prefix::seal(fs, &staged.root, tree_digest, aliases)
    };
    finish_seal(staged, result, home, fs)
}

fn finish_seal<F: Fs>(
    staged: Staged<F::Dir>,
    result: Result<Sha256, StoreError>,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<Sealed<F::Dir>, StoreError> {
    match result {
        Ok(digest) => Ok(Sealed { staged, digest }),
        Err(error) => {
            abandon(staged, home, fs);
            Err(error)
        }
    }
}

fn sealed<F: Fs>(root: &F::Dir, expected: Option<&Sha256>, fs: &F) -> Result<Sha256, StoreError> {
    let actual = tree::digest(fs, root)?;
    if let Some(&expected) = expected
        && expected != actual
    {
        return Err(StoreError::TreeDigest {
            expected,
            actual,
            via: None,
        });
    }
    harden(fs, root)?;
    fs.sync_dir(root)?;
    Ok(actual)
}

/// Seal a tree staged beside the root it will be named in, its own root
/// included: every mode exact and synced, the root `0555`, then one sync of
/// the root (RFC 2026-12-11-apply-barriers, step 3; #649). The tree is
/// complete and closed on disk before it has its name.
///
/// # Errors
///
/// What the port refuses; the staged tree is removed.
pub fn seal_closed<F: Fs>(
    staged: Staged<F::Dir>,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<Sealed<F::Dir>, StoreError> {
    let result = (|| -> Result<Sha256, StoreError> {
        let digest = tree::digest(fs, &staged.root)?;
        harden(fs, &staged.root)?;
        Ok(digest)
    })();
    finish_seal(staged, result, home, fs)
}
