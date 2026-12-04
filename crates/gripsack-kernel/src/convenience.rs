//! Spec: docs/spec/architecture.md
//!
//! Production conveniences for kernel types: formatting, parsing, ordering,
//! hashing and iteration. Nothing here is a decision and nothing here is
//! reached from the decision modules, so the Charon translation
//! (`[package.metadata.charon] start_from` in Cargo.toml) never sees it.
//! Ordering and hashing agree with `GenerationId::same`/`value` by
//! construction: both read the one `u64`.
use crate::{
    GenerationId, GenerationList,
    block::{
        Block, BlockDecision, BlockRefusal, Malformation, Newline, ScanFailure, SpliceRefusal,
    },
    ids::{CmdId, DestId, Digest},
    layer::Claim,
    mirror::{Fetch, Rule},
    publication::{Allocation, Commit, CommitFacts, CommitRefusal, FloorAction},
    retention::{
        Candidate, Fate, GcAdmission, Manifest, ManifestFacts, Scope as GcScope, Stamp, Unclosed,
    },
    selection::{SelectionIdentity, TransactionId},
};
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

macro_rules! copy_impls {
    ($($type:ty),* $(,)?) => {$(
        impl Clone for $type {
            fn clone(&self) -> Self {
                *self
            }
        }
        impl Copy for $type {}
    )*};
}

copy_impls!(
    GenerationId,
    DestId,
    Digest,
    CmdId,
    TransactionId,
    SelectionIdentity,
    GcAdmission,
    Fate,
    GcScope,
    Stamp,
    Unclosed,
    Allocation,
    FloorAction,
    CommitFacts,
    CommitRefusal,
    Commit,
    Claim,
);

macro_rules! same_eq {
    ($($type:ty => $same:expr),* $(,)?) => {$(
        impl PartialEq for $type {
            fn eq(&self, other: &Self) -> bool {
                let same: fn(&Self, &Self) -> bool = $same;
                same(self, other)
            }
        }
        impl Eq for $type {}
    )*};
}
same_eq!(
    GenerationId => |a, b| a.same(*b),
    DestId => |a, b| a.same(*b),
    Digest => |a, b| a.same(b),
    CmdId => |a, b| a.same(*b),
    TransactionId => |a, b| a.same(b),
    SelectionIdentity => |a, b| a.same(b),
    GcAdmission => |a, b| core::mem::discriminant(a) == core::mem::discriminant(b),
    Fate => |a, b| core::mem::discriminant(a) == core::mem::discriminant(b),
    GcScope => |a, b| core::mem::discriminant(a) == core::mem::discriminant(b),
    Stamp => |a, b| a.filesystem == b.filesystem && a.inode == b.inode,
    FloorAction => |a, b| match (a, b) {
        (FloorAction::Raise(a), FloorAction::Raise(b)) => a == b,
        _ => core::mem::discriminant(a) == core::mem::discriminant(b),
    },
    CommitRefusal => |a, b| core::mem::discriminant(a) == core::mem::discriminant(b),
    Claim => |a, b| a.key == b.key && a.layer == b.layer,
    Rule => |a, b| a.from == b.from && a.to == b.to,
    Fetch => |a, b| a.url == b.url && a.sha256 == b.sha256,
    Commit => |a, b| match (a, b) {
        (Commit::Refuse(a), Commit::Refuse(b)) => a == b,
        _ => core::mem::discriminant(a) == core::mem::discriminant(b),
    },
);

macro_rules! unit_debug {
    ($($type:ident { $($variant:ident),* $(,)? }),* $(,)?) => {$(
        impl fmt::Debug for $type {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(match self { $($type::$variant => stringify!($variant)),* })
            }
        }
    )*};
}
unit_debug!(
    GcAdmission {
        Admitted,
        RecoveryPending,
        CorruptCurrent
    },
    Fate { Retained, Retired },
    GcScope {
        Store,
        Prior,
        Staging
    },
    Malformation {
        Metadata,
        Nested,
        Orphan,
        Interleaved,
        Unclosed
    },
    BlockRefusal {
        Foreign,
        Unrestorable
    },
    Newline { Lf, CrLf },
    CommitRefusal {
        Reused,
        Misbound,
        BelowFloor,
        Exists
    },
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

impl fmt::Debug for TransactionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransactionId")
            .field("bytes", self.as_bytes())
            .finish()
    }
}

impl fmt::Debug for SelectionIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Legacy { generation } => f
                .debug_struct("Legacy")
                .field("generation", generation)
                .finish(),
            Self::Transaction {
                generation,
                transaction,
            } => f
                .debug_struct("Transaction")
                .field("generation", generation)
                .field("transaction", transaction)
                .finish(),
        }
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

impl fmt::Debug for Stamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stamp")
            .field("filesystem", &self.filesystem)
            .field("inode", &self.inode)
            .finish()
    }
}

impl fmt::Debug for Unclosed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (name, generation) = match self {
            Unclosed::MissingPredecessor { generation } => ("MissingPredecessor", generation),
            Unclosed::Required { generation } => ("Required", generation),
        };
        f.debug_struct(name)
            .field("generation", generation)
            .finish()
    }
}

impl fmt::Debug for ManifestFacts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ManifestFacts")
            .field("id", &self.id)
            .field("predecessors", &self.predecessors)
            .field("roots", &self.roots.len())
            .finish()
    }
}

impl fmt::Debug for Manifest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Manifest")
            .field("facts", &self.facts)
            .field("fate", &self.fate)
            .finish()
    }
}

impl fmt::Debug for Candidate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Candidate")
            .field("scope", &self.scope)
            .field("path", &alloc::string::String::from_utf8_lossy(&self.path))
            .field("stamp", &self.stamp)
            .finish()
    }
}

impl fmt::Debug for ScanFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScanFailure")
            .field("line", &self.line)
            .field("malformation", &self.malformation)
            .finish()
    }
}

impl fmt::Debug for SpliceRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SpliceRefusal::Malformed(failure) => f.debug_tuple("Malformed").field(failure).finish(),
            SpliceRefusal::Unordered => f.write_str("Unordered"),
            SpliceRefusal::Unrecognized => f.write_str("Unrecognized"),
        }
    }
}

impl fmt::Debug for BlockDecision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BlockDecision::Write => f.write_str("Write"),
            BlockDecision::Satisfied => f.write_str("Satisfied"),
            BlockDecision::Preserve => f.write_str("Preserve"),
            BlockDecision::Remove => f.write_str("Remove"),
            BlockDecision::Keep => f.write_str("Keep"),
            BlockDecision::Absent => f.write_str("Absent"),
            BlockDecision::Refuse(why) => f.debug_tuple("Refuse").field(why).finish(),
        }
    }
}

impl fmt::Debug for Block {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Block")
            .field("span", &(self.start..self.end))
            .field("content", &(self.content_start..self.content_end))
            .field("sha", &self.sha)
            .field("mode", &self.mode)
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

impl fmt::Debug for Commit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Commit::Vacuous => f.write_str("Vacuous"),
            Commit::Publish => f.write_str("Publish"),
            Commit::Refuse(why) => write!(f, "Refuse({why:?})"),
        }
    }
}

impl fmt::Debug for Claim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Claim")
            .field("key", &self.key)
            .field("layer", &self.layer)
            .finish()
    }
}

impl Clone for Rule {
    fn clone(&self) -> Self {
        Self {
            from: self.from.clone(),
            to: self.to.clone(),
        }
    }
}

impl fmt::Debug for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Rule")
            .field("from", &alloc::string::String::from_utf8_lossy(&self.from))
            .field("to", &alloc::string::String::from_utf8_lossy(&self.to))
            .finish()
    }
}

impl fmt::Debug for Fetch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Fetch")
            .field("url", &alloc::string::String::from_utf8_lossy(&self.url))
            .field("sha256", &self.sha256)
            .finish()
    }
}

macro_rules! numeric_order {
    ($($type:ty),* $(,)?) => {$(
        impl Ord for $type {
            fn cmp(&self, other: &Self) -> Ordering {
                self.value().cmp(&other.value())
            }
        }
        impl PartialOrd for $type {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }
        impl hash::Hash for $type {
            fn hash<H: hash::Hasher>(&self, state: &mut H) {
                self.value().hash(state);
            }
        }
    )*};
}
numeric_order!(DestId, CmdId);

impl hash::Hash for Digest {
    fn hash<H: hash::Hasher>(&self, state: &mut H) {
        self.as_bytes().hash(state);
    }
}
