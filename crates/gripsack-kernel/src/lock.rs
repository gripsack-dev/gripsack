//! Spec: docs/spec/lock.md
//!
//! The lock plan: what a command does with each pin, from the tools the
//! file declares, the pins the lock holds and the request. `lock`,
//! `update`, `--locked` and a command that completes the lock are this one
//! function and a mode (D-0005). A pin is found by its [`Key`]: the platform
//! it is for, the name of the tool and the spec digest of the declaration it
//! answers (D-0130). So two environments may give one name two specs, and
//! each has its pin. A pair occurs once in `declared`, a key once in `locked`.
//!
//! Proved (proofs/Kernel/Lock.lean): the plan has one action for every key
//! that is declared or locked and for no other, and the keys it does not
//! drop are the declared ones (`LOCK-1`); a pin the file still declares is
//! kept unless the request names its tool, so `Complete` moves nothing and
//! `Update(names)` only `names` (`LOCK-2`); `settled` is true exactly when
//! every action is `Keep`, which under `Complete` is when the lock holds the
//! declared pairs for this platform and no pair that is not declared
//! (`LOCK-3`); a pin for another platform stays for as long as its pair is
//! declared (`LOCK-25`).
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

/// A platform, interned by the caller.
pub type PlatformId = u32;

/// What a pin answers for.
#[derive(Clone, Copy)]
pub struct Key {
    /// The platform whose bytes it pins.
    pub platform: PlatformId,
    /// The tool.
    pub name: NameId,
    /// The declaration.
    pub spec: SpecDigest,
}

/// What the command asks of the lock.
pub enum Request {
    /// Resolve what is new or changed, drop what left the file.
    Complete,
    /// And move every pin.
    UpdateAll,
    /// And move the pins of these tools.
    Update(Vec<NameId>),
}

/// What is done with one pin.
pub enum Action {
    /// The pin stays as it is.
    Keep,
    /// Declared and not locked: resolve it.
    Resolve,
    /// Locked for this declaration and asked to move: resolve it again.
    Move,
    /// No longer declared: the pin leaves the lock.
    Drop,
}

/// The file declares `name` with `spec`.
pub fn declares(declared: &[(NameId, SpecDigest)], name: NameId, spec: SpecDigest) -> bool {
    let mut i = 0;
    while i < declared.len() {
        if declared[i].0 == name && declared[i].1 == spec {
            return true;
        }
        i += 1;
    }
    false
}

/// The lock has a pin for `key`.
pub fn holds(locked: &[Key], key: Key) -> bool {
    let mut i = 0;
    while i < locked.len() {
        if locked[i].platform == key.platform
            && locked[i].name == key.name
            && locked[i].spec == key.spec
        {
            return true;
        }
        i += 1;
    }
    false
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

/// What is done with a declared tool on this platform: `held` says that the
/// lock has its pin, `moved` that the request names it.
pub fn decide(held: bool, moved: bool) -> Action {
    if held {
        if moved { Action::Move } else { Action::Keep }
    } else {
        Action::Resolve
    }
}

/// One action per key: the declared tools in their order, for `platform`,
/// then the other pins of the lock. Of those one for another platform is
/// kept while the file declares its tool; the rest are dropped.
pub fn plan(
    platform: PlatformId,
    declared: &[(NameId, SpecDigest)],
    locked: &[Key],
    request: &Request,
) -> Vec<(Key, Action)> {
    let mut out: Vec<(Key, Action)> = Vec::new();
    let mut i = 0;
    while i < declared.len() {
        let (name, spec) = declared[i];
        let key = Key {
            platform,
            name,
            spec,
        };
        let action = decide(holds(locked, key), moves(request, name));
        out.push((key, action));
        i += 1;
    }
    let mut j = 0;
    while j < locked.len() {
        let key = locked[j];
        if !declares(declared, key.name, key.spec) {
            out.push((key, Action::Drop));
        } else if key.platform != platform {
            out.push((key, Action::Keep));
        }
        j += 1;
    }
    out
}

/// Every action is `Keep`: the lock already answers the file.
pub fn settled(plan: &[(Key, Action)]) -> bool {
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

/// The file declares a tool called `name`.
pub fn named_in(declared: &[(NameId, SpecDigest)], name: NameId) -> bool {
    let mut i = 0;
    while i < declared.len() {
        if declared[i].0 == name {
            return true;
        }
        i += 1;
    }
    false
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
                if !named_in(declared, names[i]) {
                    out.push(names[i]);
                }
                i += 1;
            }
        }
    }
    out
}
