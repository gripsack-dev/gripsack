//! Spec: docs/spec/lock.md
//!
//! The lock plan: what a command does with each tool, from the tools the
//! file declares, the tools the lock holds and the request. `lock`,
//! `update`, `--locked` and a command that completes the lock are this one
//! function and a mode (D-0005). The caller interns the names and gives
//! each tool the spec digest it was declared or locked with; a name occurs
//! once in `declared` and once in `locked`.
//!
//! Proved (proofs/Kernel/Lock.lean): the plan has one action for every name
//! that is declared or locked and for no other, and the names it does not
//! drop are the declared ones (`LOCK-1`); a locked tool whose spec is the
//! declared one is kept unless the request names it, so `Complete` moves
//! nothing and `Update(names)` only `names` (`LOCK-2`); `settled` is true
//! exactly when every action is `Keep`, which under `Complete` is when the
//! lock holds the declared tools with their specs and no other (`LOCK-3`).
use alloc::vec::Vec;

/// Admission of a validated staged pin at the head of the plan. Workers
/// never publish: the coordinator knows the refusals in the consumed prefix.
// claim: LOCK-18
pub fn publish_pin(prior_refusals: usize) -> bool {
    prior_refusals == 0
}

/// A tool's name, interned by the caller.
pub type NameId = u32;

/// The spec digest of a declaration: its eight bytes as one number.
pub type SpecDigest = u64;

/// What the command asks of the lock.
pub enum Request {
    /// Resolve what is new or changed, drop what left the file.
    Complete,
    /// And move every pin.
    UpdateAll,
    /// And move the pins of these tools.
    Update(Vec<NameId>),
}

/// What is done with one tool.
pub enum Action {
    /// The block stays as it is.
    Keep,
    /// Not locked, or locked for another declaration: resolve it.
    Resolve,
    /// Locked for this declaration and asked to move: resolve it again.
    Move,
    /// No longer declared: the block leaves the lock.
    Drop,
}

/// The spec digest `name` has in `tools`, when it is there.
pub fn find(tools: &[(NameId, SpecDigest)], name: NameId) -> Option<SpecDigest> {
    let mut i = 0;
    while i < tools.len() {
        if tools[i].0 == name {
            return Some(tools[i].1);
        }
        i += 1;
    }
    None
}

/// `name` is one of `names`.
pub fn named(names: &[NameId], name: NameId) -> bool {
    let mut i = 0;
    while i < names.len() {
        if names[i] == name {
            return true;
        }
        i += 1;
    }
    false
}

/// The request moves the pin of `name`.
pub fn moves(request: &Request, name: NameId) -> bool {
    match request {
        Request::Complete => false,
        Request::UpdateAll => true,
        Request::Update(names) => named(names, name),
    }
}

/// What is done with a declared tool: `locked` is the spec digest the lock
/// has for it, `spec` the one it is declared with.
pub fn decide(locked: Option<SpecDigest>, spec: SpecDigest, moved: bool) -> Action {
    match locked {
        None => Action::Resolve,
        Some(held) => {
            if held != spec {
                Action::Resolve
            } else if moved {
                Action::Move
            } else {
                Action::Keep
            }
        }
    }
}

/// One action per tool: the declared tools in their order, then the tools
/// only the lock has, each dropped.
pub fn plan(
    declared: &[(NameId, SpecDigest)],
    locked: &[(NameId, SpecDigest)],
    request: &Request,
) -> Vec<(NameId, Action)> {
    let mut out: Vec<(NameId, Action)> = Vec::new();
    let mut i = 0;
    while i < declared.len() {
        let (name, spec) = declared[i];
        let action = decide(find(locked, name), spec, moves(request, name));
        out.push((name, action));
        i += 1;
    }
    let mut j = 0;
    while j < locked.len() {
        let name = locked[j].0;
        if find(declared, name).is_none() {
            out.push((name, Action::Drop));
        }
        j += 1;
    }
    out
}

/// Every action is `Keep`: the lock already answers the file.
pub fn settled(plan: &[(NameId, Action)]) -> bool {
    let mut i = 0;
    while i < plan.len() {
        match plan[i].1 {
            Action::Keep => {}
            Action::Resolve | Action::Move | Action::Drop => return false,
        }
        i += 1;
    }
    true
}

/// The names a request asks to move that the file does not declare
/// (`E0221`), in the order the request gives them.
pub fn unknown(declared: &[(NameId, SpecDigest)], request: &Request) -> Vec<NameId> {
    let mut out: Vec<NameId> = Vec::new();
    match request {
        Request::Complete | Request::UpdateAll => {}
        Request::Update(names) => {
            let mut i = 0;
            while i < names.len() {
                if find(declared, names[i]).is_none() {
                    out.push(names[i]);
                }
                i += 1;
            }
        }
    }
    out
}
