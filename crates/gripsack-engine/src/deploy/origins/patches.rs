//! Spec: docs/spec/patch.md
//!
//! The ledger's part on patched files: which keys are Gripsack's, with what
//! it wrote there and what each had before.

use super::super::generation::{Generation, Key, Slot};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Keys by destination.
type ByFile = BTreeMap<String, Vec<Key>>;

/// The keys Gripsack has in the files it patches.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Patches {
    /// As Gripsack wrote them. A switch changes them when it is over, for
    /// each file it did not leave.
    keys: ByFile,
    /// Those the switch now under way adds. Of one that never began they say
    /// nothing.
    coming: ByFile,
}

impl Patches {
    pub(super) fn is_empty(&self) -> bool {
        self.keys.is_empty() && self.coming.is_empty()
    }

    fn key(&self, destination: &str, path: &[String]) -> Option<&Key> {
        [&self.keys, &self.coming]
            .into_iter()
            .filter_map(|keys| keys.get(destination))
            .flatten()
            .find(|key| key.path == path)
    }

    /// `slot` with what each of its keys had before.
    pub(super) fn join(&self, slot: &mut Slot) {
        let Some(keys) = &mut slot.keys else {
            return;
        };
        for key in &mut keys.values {
            let held = self.key(&slot.destination, &key.path);
            key.displaced = held.and_then(|held| held.displaced.clone());
        }
    }

    /// The keys Gripsack has in a file in place of those of its entry: a
    /// switch may have left the file, with the keys of the entry before.
    pub(super) fn has(&self, slot: &mut Slot) -> bool {
        let Some(keys) = &mut slot.keys else {
            return true;
        };
        let Some(held) = self.keys.get(&slot.destination) else {
            return false;
        };
        keys.values.clone_from(held);
        slot.object = keys.object();
        true
    }

    /// The switch from `from` begins, and adds `coming`.
    pub(super) fn switching(&self, from: Option<&Generation>, coming: ByFile) -> Self {
        let mut keys = self.keys.clone();
        keys.retain(|path, _| from.is_some_and(|from| from.slot(path).is_some()));
        Self { keys, coming }
    }

    /// The switch is over: each file that was not `left` has the keys of its
    /// entry in `to`.
    pub(super) fn settled<'t>(
        &self,
        to: impl Iterator<Item = &'t Slot>,
        left: impl Fn(&str) -> bool,
    ) -> Self {
        let mut keys = ByFile::new();
        for slot in to {
            let Some(wanted) = &slot.keys else {
                continue;
            };
            let destination = &slot.destination;
            let held = if left(destination) {
                self.keys.get(destination).cloned()
            } else {
                let entered = |key: &&Key| self.key(destination, &key.path).is_some();
                Some(wanted.values.iter().filter(entered).cloned().collect())
            };
            if let Some(held) = held {
                keys.insert(destination.clone(), held);
            }
        }
        Self {
            keys,
            coming: ByFile::new(),
        }
    }
}
