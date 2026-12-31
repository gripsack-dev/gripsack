//! Spec: docs/spec/patch.md
//!
//! Some keys of a file whose other keys are a program's (`patch`). The
//! engine reads the file as a document and gives the kernel one [`Cell`] for
//! each key a generation owns, and one more, owned by nobody, for everything
//! else the document holds: its digest is that of the document without the
//! owned keys. Values are digests; the engine has the texts.
//!
//! Proved (proofs/Kernel/Patch.lean): what is not owned never changes
//! (`patch_preserves_complement`), what is owned is what the manifest says
//! (`patch_put_get`), a document that is settled is left as it is
//! (`patch_get_put`), the last switch is the only one that counts
//! (`patch_put_put`), and undo gives every key back what it had
//! (`patch_undo_exact`), all `DEP-69`; what a user put at an owned key is
//! replaced only with consent and never undone over (`DEP-70`).
use crate::ids::Digest;
use alloc::vec::Vec;

/// One key of a document, or everything else in it. `None` is a key that is
/// not there, or that a generation does not own.
pub struct Cell {
    /// What the document has.
    pub live: Option<Digest>,
    /// What the generation being left wrote there.
    pub from: Option<Digest>,
    /// What the generation being entered wants there.
    pub to: Option<Digest>,
    /// What was there before Gripsack had the key.
    pub origin: Option<Digest>,
}

/// How a document stands to what a switch makes of it.
pub enum Reading {
    /// It is that already.
    Met,
    /// Only what Gripsack wrote, or nothing, gives way.
    Ours,
    /// An owned key holds what neither generation wrote.
    Theirs,
}

fn same(a: &Option<Digest>, b: &Option<Digest>) -> bool {
    match a {
        Some(a) => match b {
            Some(b) => a.same(b),
            None => false,
        },
        None => b.is_none(),
    }
}

/// A key that is no longer owned has what it had before, unless someone
/// changed it since: then it is theirs.
fn undone(cell: &Cell) -> Option<Digest> {
    if cell.live.is_none() || same(&cell.live, &cell.from) {
        cell.origin
    } else {
        cell.live
    }
}

/// claim: DEP-69
/// What the switch makes of one key.
pub fn wanted(cell: &Cell) -> Option<Digest> {
    if cell.to.is_some() {
        cell.to
    } else if cell.from.is_some() {
        undone(cell)
    } else {
        cell.live
    }
}

/// claim: DEP-70
/// The key is wanted and holds what neither generation wrote.
pub fn theirs(cell: &Cell) -> bool {
    cell.to.is_some()
        && cell.live.is_some()
        && !same(&cell.live, &cell.to)
        && !same(&cell.live, &cell.from)
}

/// claim: DEP-70
/// What a key that is no longer owned had before and does not get back,
/// because someone changed it since. It gets a record.
pub fn forsaken(cell: &Cell) -> Option<Digest> {
    if cell.to.is_none()
        && cell.from.is_some()
        && cell.live.is_some()
        && !same(&cell.live, &cell.from)
        && !same(&cell.live, &cell.origin)
    {
        cell.origin
    } else {
        None
    }
}

/// claim: DEP-69
/// The document after the switch, key by key.
pub fn patched(cells: &[Cell]) -> Vec<Option<Digest>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < cells.len() {
        out.push(wanted(&cells[i]));
        i += 1;
    }
    out
}

fn any_theirs(cells: &[Cell]) -> bool {
    let mut i = 0;
    while i < cells.len() {
        if theirs(&cells[i]) {
            return true;
        }
        i += 1;
    }
    false
}

fn all_met(cells: &[Cell]) -> bool {
    let mut i = 0;
    while i < cells.len() {
        if !same(&wanted(&cells[i]), &cells[i].live) {
            return false;
        }
        i += 1;
    }
    true
}

/// claim: DEP-70
/// How the whole document stands.
pub fn reading(cells: &[Cell]) -> Reading {
    if any_theirs(cells) {
        Reading::Theirs
    } else if all_met(cells) {
        Reading::Met
    } else {
        Reading::Ours
    }
}
