//! Spec: docs/spec/store.md
//!
//! The one replacement of an object that already has its name (`doctor --repair`).

use super::staged::parent;
use super::{Sealed, abandon, stage_beside};
use crate::fs_exec::{self, Slots};
use crate::port::{Fs, Locks, Name};
use crate::store::{Area, Home, Sha256, StoreError};
use gripsack_kernel::{fs_plan, ids::Digest, repair};
use std::io;

/// The store lock held exclusively for the entire repair, including re-admission.
/// The caller acquires the lifecycle lock first.
pub struct RepairGuard<G> {
    _exclusive: G,
}

pub fn repair_guard<L: Locks>(locks: &L) -> io::Result<RepairGuard<L::Guard>> {
    Ok(RepairGuard {
        _exclusive: locks.exclusive(&Name::new(crate::store::STORE_LOCK)?)?,
    })
}

impl<G> RepairGuard<G> {
    /// Exchange a known corrupt tree only with a sealed candidate of exactly
    /// the requested identity. No unlink-first or non-atomic fallback. The
    /// old tree under the sibling name is now ordinary sweepable debris.
    pub fn replace<F: Fs>(
        &self,
        expected: Sha256,
        candidate: Option<Sealed<F::Dir>>,
        area: Area,
        home: &Home<F::Dir>,
        fs: &F,
    ) -> Result<bool, StoreError> {
        self.replace_named(expected, expected, candidate, area, home, fs)
    }

    /// Exchange the store entry named `target` only when `candidate`'s sealed
    /// tree digest equals `expected` (`STORE-15`, `#709`). For content-addressed
    /// trees `target == expected`; for an input-addressed Conda prefix `target`
    /// is the prefix digest and `expected` is the tree digest recorded in
    /// `conda-meta/gripsack-tree`.
    pub fn replace_named<F: Fs>(
        &self,
        target: Sha256,
        expected: Sha256,
        candidate: Option<Sealed<F::Dir>>,
        area: Area,
        home: &Home<F::Dir>,
        fs: &F,
    ) -> Result<bool, StoreError> {
        let digest = |sha: Sha256| Digest::from_bytes(*sha.as_bytes());
        let facts = repair::RepairFacts {
            is_private: false,
            is_theirs: false,
            is_leased: false,
            is_deployed: true,
            expected: digest(expected),
            candidate: candidate.as_ref().map(|tree| digest(tree.digest)),
        };
        match (repair::classify(&facts), candidate) {
            (repair::RepairDisposition::ExchangeVerified, Some(sealed)) => {
                let root = home.root(area);
                let staged = sealed.staged;
                let sibling = if staged.beside == Some(area) {
                    staged.name.clone()
                } else {
                    let reserved = stage_beside(home, area, fs)?;
                    let from = parent(&staged, home);
                    fs.rename(from, &staged.name, root, &reserved.name)?;
                    fs.sync_dir(root)?;
                    fs.sync_dir(from)?;
                    reserved.name
                };
                let target_name = target.name()?;
                let mut slots = Slots::new();
                let root_slot = slots.push_dir(root)?;
                let cand_slot = slots.push_dir(&staged.root)?;
                let sibling_slot = slots.push_name(sibling)?;
                let target_slot = slots.push_name(target_name)?;
                let ops =
                    fs_plan::repair_exchange_plan(root_slot, cand_slot, sibling_slot, target_slot);
                fs_exec::run(fs, &ops, &[root_slot], &mut slots)?;
                Ok(true)
            }
            (
                repair::RepairDisposition::CannotExchange(repair::ExchangeRefusal::WrongTree),
                Some(sealed),
            ) => {
                let actual = sealed.digest;
                abandon(sealed.staged, home, fs);
                Err(StoreError::TreeDigest {
                    expected,
                    actual,
                    via: None,
                })
            }
            (
                repair::RepairDisposition::CannotExchange(repair::ExchangeRefusal::Unavailable),
                None,
            ) => Ok(false),
            (
                repair::RepairDisposition::ExchangeVerified
                | repair::RepairDisposition::CannotExchange(repair::ExchangeRefusal::WrongTree)
                | repair::RepairDisposition::KeepTheirs
                | repair::RepairDisposition::DeferHeldRoot
                | repair::RepairDisposition::Retire,
                None,
            ) => Err(StoreError::Internal("inconsistent repair decision".into())),
            (
                repair::RepairDisposition::CannotExchange(repair::ExchangeRefusal::Unavailable)
                | repair::RepairDisposition::KeepTheirs
                | repair::RepairDisposition::DeferHeldRoot
                | repair::RepairDisposition::Retire,
                Some(sealed),
            ) => {
                abandon(sealed.into_staged(), home, fs);
                Err(StoreError::Internal("inconsistent repair decision".into()))
            }
        }
    }
}
