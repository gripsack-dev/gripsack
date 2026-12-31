//! Spec: docs/spec/architecture.md
//!
//! Conveniences of generations, identifiers and retention.

use crate::block::{Malformation, Newline};
use crate::converge::{Command, Cut, End, Fill, Note, Phase, Then, Turn};
use crate::deploy::{Action, Area, Entry, Kept, Live, Mode};
use crate::ids::{CmdId, DestId, Digest};
use crate::mirror::{Fetch, Rule};
use crate::publication::{Allocation, FloorAction};
use crate::retention::{Inventory, Pins, Plan};
use crate::{GenerationId, GenerationList};
use alloc::vec::Vec;
use core::{cmp::Ordering, fmt, hash, ops::Deref, str::FromStr};

impl fmt::Display for GenerationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.value().fmt(f)
    }
}

impl FromStr for GenerationId {
    type Err = core::num::ParseIntError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.parse().map(Self::new)
    }
}

impl Ord for GenerationId {
    fn cmp(&self, other: &Self) -> Ordering {
        self.value().cmp(&other.value())
    }
}

impl PartialOrd for GenerationId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl hash::Hash for GenerationId {
    fn hash<H: hash::Hasher>(&self, state: &mut H) {
        self.value().hash(state);
    }
}

impl Deref for GenerationList {
    type Target = [GenerationId];

    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

impl IntoIterator for GenerationList {
    type Item = GenerationId;
    type IntoIter = alloc::vec::IntoIter<GenerationId>;

    fn into_iter(self) -> Self::IntoIter {
        self.into_vec().into_iter()
    }
}

impl<'a> IntoIterator for &'a GenerationList {
    type Item = &'a GenerationId;
    type IntoIter = core::slice::Iter<'a, GenerationId>;

    fn into_iter(self) -> Self::IntoIter {
        self.as_slice().iter()
    }
}

impl Clone for GenerationList {
    fn clone(&self) -> Self {
        GenerationList::new(self.to_vec()).unwrap_or_else(GenerationList::empty)
    }
}

impl GenerationList {
    /// The admitted identities, for callers that need to own them again.
    pub fn to_vec(&self) -> Vec<GenerationId> {
        self.as_slice().to_vec()
    }
}

// ---- trait impls the decision modules would otherwise derive -------------
//
// Charon translates every impl in a module it starts from, derived or not,
// so the kernel modules carry no `#[derive]`; the impls live here, unreached
// by the translation. Equality delegates to the kernel's `same` functions,
// so `==` and the proved identity agree by construction.

copy_impls!(
    GenerationId,
    DestId,
    Digest,
    CmdId,
    Allocation,
    FloorAction,
    Mode,
    Kept,
    Entry,
    Live,
    Action,
    Area,
    Fill,
    Cut,
    Note,
    End,
    Then,
    Phase,
    Turn,
    Command,
);

same_eq!(
    GenerationId => |a, b| a.same(*b),
    DestId => |a, b| a.same(*b),
    Digest => |a, b| a.same(b),
    CmdId => |a, b| a.same(*b),
    FloorAction => |a, b| match (a, b) {
        (FloorAction::Raise(a), FloorAction::Raise(b)) => a == b,
        _ => core::mem::discriminant(a) == core::mem::discriminant(b),
    },
    Rule => |a, b| a.from == b.from && a.to == b.to,
    Fetch => |a, b| a.url == b.url && a.sha256 == b.sha256,
    Mode => |a, b| core::mem::discriminant(a) == core::mem::discriminant(b),
    Area => |a, b| core::mem::discriminant(a) == core::mem::discriminant(b),
    Kept => |a, b| a.object == b.object && a.perm == b.perm,
    Entry => |a, b| a.same(b),
    Live => |a, b| match (a, b) {
        (Live::Node { object: a, perm: p }, Live::Node { object: b, perm: q }) => a == b && p == q,
        (Live::Span { digest: a }, Live::Span { digest: b }) => a == b,
        _ => core::mem::discriminant(a) == core::mem::discriminant(b),
    },
    Action => |a, b| match (a, b) {
        (Action::Restore(a), Action::Restore(b)) => a == b,
        (Action::Unrestored(a), Action::Unrestored(b)) => a == b,
        _ => core::mem::discriminant(a) == core::mem::discriminant(b),
    },
    Fill => |a, b| match (a, b) {
        (Fill::Node { object: a, perm: p }, Fill::Node { object: b, perm: q }) => a == b && p == q,
        _ => core::mem::discriminant(a) == core::mem::discriminant(b),
    },
    Cut => |a, b| core::mem::discriminant(a) == core::mem::discriminant(b),
    Note => |a, b| core::mem::discriminant(a) == core::mem::discriminant(b),
    End => |a, b| core::mem::discriminant(a) == core::mem::discriminant(b),
    Then => |a, b| core::mem::discriminant(a) == core::mem::discriminant(b),
    Phase => |a, b| match (a, b) {
        (Phase::Reverting(a), Phase::Reverting(b)) => a == b,
        (Phase::Discarding(a), Phase::Discarding(b)) => a == b,
        (Phase::Keeping(a), Phase::Keeping(b)) => a == b,
        (Phase::Reporting(a), Phase::Reporting(b)) => a == b,
        (Phase::Halted(a), Phase::Halted(b)) => a == b,
        _ => core::mem::discriminant(a) == core::mem::discriminant(b),
    },
    Command => |a, b| match (a, b) {
        (Command::Observe(a), Command::Observe(b)) => a == b,
        (Command::Record(a, k), Command::Record(b, l)) => a == b && k == l,
        (Command::Report(a, m), Command::Report(b, n)) => a == b && m == n,
        (Command::Create(a, f), Command::Create(b, g)) => a == b && f == g,
        (Command::Exchange(a, f), Command::Exchange(b, g)) => a == b && f == g,
        (Command::Withdraw(a), Command::Withdraw(b)) => a == b,
        (Command::Splice(a, c), Command::Splice(b, d)) => a == b && c == d,
        (Command::Revert(a), Command::Revert(b)) => a == b,
        (Command::Discard(a), Command::Discard(b)) => a == b,
        (Command::Keep(a), Command::Keep(b)) => a == b,
        (Command::Halt(a), Command::Halt(b)) => a == b,
        _ => core::mem::discriminant(a) == core::mem::discriminant(b),
    },
);

unit_debug!(
    Malformation {
        Metadata,
        Nested,
        Orphan,
        Interleaved,
        Unclosed
    },
    Newline { Lf, CrLf },
    Mode {
        Link,
        Copy,
        Block,
        Patch,
        Seed,
        Absent
    },
    Area { Shared, Private },
    Cut { Upsert, Remove },
    Note {
        Drift,
        Unrestored,
        Raced,
        Displaced
    },
    End {
        Settled,
        Failed,
        Refused
    },
    Then { Next, Again },
);

impl fmt::Debug for GenerationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GenerationId")
            .field("number", &self.value())
            .finish()
    }
}

impl fmt::Debug for GenerationList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GenerationList")
            .field("ids", &self.as_slice())
            .finish()
    }
}

impl fmt::Debug for DestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("DestId").field(&self.value()).finish()
    }
}

impl fmt::Debug for CmdId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("CmdId").field(&self.value()).finish()
    }
}

impl fmt::Debug for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Digest(")?;
        for byte in self.as_bytes() {
            write!(f, "{byte:02x}")?;
        }
        f.write_str(")")
    }
}

impl fmt::Debug for Pins {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pins")
            .field("generation", &self.generation)
            .field("entries", &self.entries)
            .field("displaced", &self.displaced)
            .finish()
    }
}

impl fmt::Debug for Inventory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Inventory")
            .field("generations", &self.generations)
            .field("current", &self.current)
            .field("pending", &self.pending)
            .field("manifests", &self.manifests)
            .field("roots", &self.roots)
            .field("objects", &self.objects)
            .finish()
    }
}

impl fmt::Debug for Plan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plan")
            .field("prune", &self.prune)
            .field("delete", &self.delete)
            .finish()
    }
}

impl fmt::Debug for FloorAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FloorAction::Nothing => f.write_str("Nothing"),
            FloorAction::Seal => f.write_str("Seal"),
            FloorAction::Raise(floor) => write!(f, "Raise({floor:?})"),
        }
    }
}

impl hash::Hash for Digest {
    fn hash<H: hash::Hasher>(&self, state: &mut H) {
        self.as_bytes().hash(state);
    }
}

// ---- deployment (docs/spec/deploy.md) ---------------------------------------
