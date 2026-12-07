//! Spec: docs/spec/store.md
//!
//! Merging two observed server cooldowns. An unknown reset bounds the rest
//! of the command. The host compares monotonic instants only when both are
//! known. Equal bounds keep the original diagnostic.

pub fn replace(old_known: bool, new_known: bool, new_later: bool) -> bool {
    old_known && (!new_known || new_later)
}
