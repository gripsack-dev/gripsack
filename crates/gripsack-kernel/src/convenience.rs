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
    block::{Block, Malformation, Newline, ScanFailure, SpliceRefusal},
    converge::{Command, Cut, End, Fill, Note, Phase, Then, Turn},
    deploy::{Action, Area, Entry, Kept, Live, Mode, Settle},
    discover::{Choice, Kind as WorkspaceKind, Scope},
    env_admit::{HostCaps, HostNeeds, Missing},
    fs_plan::{Op, WellFormedError},
    ids::{CmdId, DestId, Digest},
    inputs::{AtomDiff, AtomDigest, DiffOp, DueReason, HookDisposition, HookRecord, InputKind},
    mirror::{Fetch, Rule},
    overlay::{EntryKind, OverlayClaim, OverlayError, ResolvedEntry},
    publication::{Allocation, FloorAction},
    repair::{ExchangeRefusal, RepairDisposition, RepairFacts},
    retention::{Inventory, Pins, Plan},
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
    Malformation {
        Metadata,
        Nested,
        Orphan,
        Interleaved,
        Unclosed
    },
    Newline { Lf, CrLf },
    Mode { Link, Copy, Block },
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

// ---- deployment (docs/spec/deploy.md) ---------------------------------------

impl fmt::Debug for Kept {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Kept({:?}, {:04o})", self.object, self.perm)
    }
}

impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("mode", &self.mode)
            .field("object", &self.object)
            .field("exec", &self.exec)
            .field("private", &self.private)
            .field("displaced", &self.displaced)
            .finish()
    }
}

impl fmt::Debug for Live {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Live::Absent => f.write_str("Absent"),
            Live::Stable => f.write_str("Stable"),
            Live::Node { object, perm } => write!(f, "Node({object:?}, {perm:04o})"),
            Live::Span { digest } => write!(f, "Span({digest:?})"),
            Live::Other => f.write_str("Other"),
        }
    }
}

impl Clone for Settle {
    fn clone(&self) -> Self {
        *self
    }
}

impl Copy for Settle {}

impl PartialEq for Settle {
    fn eq(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Settle::Unchanged, Settle::Unchanged)
                | (Settle::Repair, Settle::Repair)
                | (Settle::Drifted, Settle::Drifted)
        )
    }
}

impl Eq for Settle {}

impl fmt::Debug for Settle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Settle::Unchanged => f.write_str("Unchanged"),
            Settle::Repair => f.write_str("Repair"),
            Settle::Drifted => f.write_str("Drifted"),
        }
    }
}

impl fmt::Debug for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Action::Nothing => f.write_str("Nothing"),
            Action::Install => f.write_str("Install"),
            Action::Displace => f.write_str("Displace"),
            Action::Remove => f.write_str("Remove"),
            Action::Restore(kept) => write!(f, "Restore({kept:?})"),
            Action::Unrestored(kept) => write!(f, "Unrestored({kept:?})"),
            Action::Drift => f.write_str("Drift"),
        }
    }
}

impl fmt::Debug for Fill {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Fill::Link => f.write_str("Link"),
            Fill::Node { object, perm } => write!(f, "Node({object:?}, {perm:04o})"),
        }
    }
}

impl fmt::Debug for Phase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Phase::Observing => f.write_str("Observing"),
            Phase::Recording => f.write_str("Recording"),
            Phase::Creating => f.write_str("Creating"),
            Phase::Taking => f.write_str("Taking"),
            Phase::Splicing => f.write_str("Splicing"),
            Phase::Reverting(wrote) => write!(f, "Reverting({wrote:?})"),
            Phase::Discarding(then) => write!(f, "Discarding({then:?})"),
            Phase::Keeping(then) => write!(f, "Keeping({then:?})"),
            Phase::Reporting(then) => write!(f, "Reporting({then:?})"),
            Phase::Syncing => f.write_str("Syncing"),
            Phase::Forgetting => f.write_str("Forgetting"),
            Phase::Announcing => f.write_str("Announcing"),
            Phase::Clearing => f.write_str("Clearing"),
            Phase::Halted(end) => write!(f, "Halted({end:?})"),
        }
    }
}

impl fmt::Debug for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Command::Observe(dest) => write!(f, "Observe({})", dest.value()),
            Command::Record(dest, kept) => write!(f, "Record({}, {kept:?})", dest.value()),
            Command::Report(dest, note) => write!(f, "Report({}, {note:?})", dest.value()),
            Command::Create(dest, fill) => write!(f, "Create({}, {fill:?})", dest.value()),
            Command::Exchange(dest, fill) => write!(f, "Exchange({}, {fill:?})", dest.value()),
            Command::Withdraw(dest) => write!(f, "Withdraw({})", dest.value()),
            Command::Splice(dest, cut) => write!(f, "Splice({}, {cut:?})", dest.value()),
            Command::Revert(dest) => write!(f, "Revert({})", dest.value()),
            Command::Discard(dest) => write!(f, "Discard({})", dest.value()),
            Command::Keep(dest) => write!(f, "Keep({})", dest.value()),
            Command::Sync => f.write_str("Sync"),
            Command::ForgetHooks => f.write_str("ForgetHooks"),
            Command::Announce => f.write_str("Announce"),
            Command::ClearPending => f.write_str("ClearPending"),
            Command::Halt(end) => write!(f, "Halt({end:?})"),
        }
    }
}

copy_impls!(WorkspaceKind, Scope, Choice, EntryKind, OverlayError);

impl PartialEq for WorkspaceKind {
    fn eq(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (WorkspaceKind::Project, WorkspaceKind::Project)
                | (WorkspaceKind::Home, WorkspaceKind::Home)
        )
    }
}
impl Eq for WorkspaceKind {}

impl fmt::Debug for WorkspaceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WorkspaceKind::Project => f.write_str("Project"),
            WorkspaceKind::Home => f.write_str("Home"),
        }
    }
}

impl PartialEq for Scope {
    fn eq(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Scope::ProjectOrHome, Scope::ProjectOrHome)
                | (Scope::Home, Scope::Home)
                | (Scope::HomeOrProject, Scope::HomeOrProject)
        )
    }
}
impl Eq for Scope {}

impl fmt::Debug for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Scope::ProjectOrHome => f.write_str("ProjectOrHome"),
            Scope::Home => f.write_str("Home"),
            Scope::HomeOrProject => f.write_str("HomeOrProject"),
        }
    }
}

impl PartialEq for Choice {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Choice::Ancestor(a, ka), Choice::Ancestor(b, kb)) => a == b && ka == kb,
            (Choice::Home, Choice::Home) | (Choice::Nothing, Choice::Nothing) => true,
            (Choice::Ancestor(..), _) | (Choice::Home, _) | (Choice::Nothing, _) => false,
        }
    }
}
impl Eq for Choice {}

impl fmt::Debug for Choice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Choice::Ancestor(i, k) => write!(f, "Ancestor({i}, {k:?})"),
            Choice::Home => f.write_str("Home"),
            Choice::Nothing => f.write_str("Nothing"),
        }
    }
}

impl PartialEq for EntryKind {
    fn eq(&self, other: &Self) -> bool {
        crate::overlay::same_kind(self, other)
    }
}
impl Eq for EntryKind {}

impl fmt::Debug for EntryKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EntryKind::TreeLeaf => f.write_str("TreeLeaf"),
            EntryKind::FileRule { whole_dir } => {
                write!(f, "FileRule {{ whole_dir: {whole_dir} }}")
            }
            EntryKind::Command => f.write_str("Command"),
            EntryKind::Part => f.write_str("Part"),
            EntryKind::Scalar => f.write_str("Scalar"),
        }
    }
}

impl PartialEq for OverlayError {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                OverlayError::PathClash {
                    first: a1,
                    second: a2,
                },
                OverlayError::PathClash {
                    first: b1,
                    second: b2,
                },
            ) => a1 == b1 && a2 == b2,
            (
                OverlayError::HiddenLeaf { leaf: a1, rule: a2 },
                OverlayError::HiddenLeaf { leaf: b1, rule: b2 },
            ) => a1 == b1 && a2 == b2,
            (OverlayError::PathClash { .. }, OverlayError::HiddenLeaf { .. })
            | (OverlayError::HiddenLeaf { .. }, OverlayError::PathClash { .. }) => false,
        }
    }
}
impl Eq for OverlayError {}

impl fmt::Debug for OverlayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OverlayError::PathClash { first, second } => {
                write!(f, "PathClash {{ first: {first}, second: {second} }}")
            }
            OverlayError::HiddenLeaf { leaf, rule } => {
                write!(f, "HiddenLeaf {{ leaf: {leaf}, rule: {rule} }}")
            }
        }
    }
}

impl Clone for OverlayClaim {
    fn clone(&self) -> Self {
        Self {
            path: self.path.clone(),
            case_key: self.case_key.clone(),
            layer: self.layer,
            kind: self.kind,
            payload: self.payload,
        }
    }
}

impl PartialEq for OverlayClaim {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
            && self.case_key == other.case_key
            && self.layer == other.layer
            && self.kind == other.kind
            && self.payload == other.payload
    }
}
impl Eq for OverlayClaim {}

impl fmt::Debug for OverlayClaim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OverlayClaim")
            .field("path", &self.path)
            .field("case_key", &self.case_key)
            .field("layer", &self.layer)
            .field("kind", &self.kind)
            .field("payload", &self.payload)
            .finish()
    }
}

impl Clone for ResolvedEntry {
    fn clone(&self) -> Self {
        Self {
            path: self.path.clone(),
            case_key: self.case_key.clone(),
            layer: self.layer,
            kind: self.kind,
            payload: self.payload,
        }
    }
}

impl PartialEq for ResolvedEntry {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
            && self.case_key == other.case_key
            && self.layer == other.layer
            && self.kind == other.kind
            && self.payload == other.payload
    }
}
impl Eq for ResolvedEntry {}

impl fmt::Debug for ResolvedEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedEntry")
            .field("path", &self.path)
            .field("case_key", &self.case_key)
            .field("layer", &self.layer)
            .field("kind", &self.kind)
            .field("payload", &self.payload)
            .finish()
    }
}

impl Clone for HostNeeds {
    fn clone(&self) -> Self {
        Self {
            glibc: self.glibc.clone(),
            libraries: self.libraries.clone(),
        }
    }
}

impl PartialEq for HostNeeds {
    fn eq(&self, other: &Self) -> bool {
        self.glibc == other.glibc && self.libraries == other.libraries
    }
}
impl Eq for HostNeeds {}

impl fmt::Debug for HostNeeds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostNeeds")
            .field("glibc", &self.glibc)
            .field("libraries", &self.libraries)
            .finish()
    }
}

impl Clone for HostCaps {
    fn clone(&self) -> Self {
        Self {
            glibc: self.glibc.clone(),
            libraries: self.libraries.clone(),
        }
    }
}

impl PartialEq for HostCaps {
    fn eq(&self, other: &Self) -> bool {
        self.glibc == other.glibc && self.libraries == other.libraries
    }
}
impl Eq for HostCaps {}

impl fmt::Debug for HostCaps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostCaps")
            .field("glibc", &self.glibc)
            .field("libraries", &self.libraries)
            .finish()
    }
}

impl Clone for Missing {
    fn clone(&self) -> Self {
        match self {
            Missing::GlibcUnknown => Missing::GlibcUnknown,
            Missing::GlibcTooOld => Missing::GlibcTooOld,
            Missing::Libraries(libs) => Missing::Libraries(libs.clone()),
        }
    }
}

impl PartialEq for Missing {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Missing::GlibcUnknown, Missing::GlibcUnknown)
            | (Missing::GlibcTooOld, Missing::GlibcTooOld) => true,
            (Missing::Libraries(a), Missing::Libraries(b)) => a == b,
            (Missing::GlibcUnknown, _) | (Missing::GlibcTooOld, _) | (Missing::Libraries(_), _) => {
                false
            }
        }
    }
}
impl Eq for Missing {}

impl fmt::Debug for Missing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Missing::GlibcUnknown => f.write_str("GlibcUnknown"),
            Missing::GlibcTooOld => f.write_str("GlibcTooOld"),
            Missing::Libraries(libs) => write!(f, "Libraries({libs:?})"),
        }
    }
}

copy_impls!(
    Op,
    WellFormedError,
    ExchangeRefusal,
    RepairDisposition,
    RepairFacts
);

impl PartialEq for WellFormedError {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                WellFormedError::UnsyncedPublish { op_index: a },
                WellFormedError::UnsyncedPublish { op_index: b },
            )
            | (
                WellFormedError::CrossParentReadOnlyMove { op_index: a },
                WellFormedError::CrossParentReadOnlyMove { op_index: b },
            )
            | (
                WellFormedError::UnprotectedDelete { op_index: a },
                WellFormedError::UnprotectedDelete { op_index: b },
            ) => a == b,
            (WellFormedError::UnsyncedPublish { .. }, _)
            | (WellFormedError::CrossParentReadOnlyMove { .. }, _)
            | (WellFormedError::UnprotectedDelete { .. }, _) => false,
        }
    }
}
impl Eq for WellFormedError {}

impl fmt::Debug for WellFormedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WellFormedError::UnsyncedPublish { op_index } => {
                write!(f, "UnsyncedPublish {{ op_index: {op_index} }}")
            }
            WellFormedError::CrossParentReadOnlyMove { op_index } => {
                write!(f, "CrossParentReadOnlyMove {{ op_index: {op_index} }}")
            }
            WellFormedError::UnprotectedDelete { op_index } => {
                write!(f, "UnprotectedDelete {{ op_index: {op_index} }}")
            }
        }
    }
}

impl PartialEq for ExchangeRefusal {
    fn eq(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (ExchangeRefusal::Unavailable, ExchangeRefusal::Unavailable)
                | (ExchangeRefusal::WrongTree, ExchangeRefusal::WrongTree)
        )
    }
}
impl Eq for ExchangeRefusal {}

impl fmt::Debug for ExchangeRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExchangeRefusal::Unavailable => f.write_str("Unavailable"),
            ExchangeRefusal::WrongTree => f.write_str("WrongTree"),
        }
    }
}

impl PartialEq for RepairDisposition {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (RepairDisposition::KeepTheirs, RepairDisposition::KeepTheirs)
            | (RepairDisposition::DeferHeldRoot, RepairDisposition::DeferHeldRoot)
            | (RepairDisposition::ExchangeVerified, RepairDisposition::ExchangeVerified)
            | (RepairDisposition::Retire, RepairDisposition::Retire) => true,
            (RepairDisposition::CannotExchange(a), RepairDisposition::CannotExchange(b)) => a == b,
            (RepairDisposition::KeepTheirs, _)
            | (RepairDisposition::DeferHeldRoot, _)
            | (RepairDisposition::ExchangeVerified, _)
            | (RepairDisposition::CannotExchange(_), _)
            | (RepairDisposition::Retire, _) => false,
        }
    }
}
impl Eq for RepairDisposition {}

impl fmt::Debug for RepairDisposition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RepairDisposition::KeepTheirs => f.write_str("KeepTheirs"),
            RepairDisposition::DeferHeldRoot => f.write_str("DeferHeldRoot"),
            RepairDisposition::ExchangeVerified => f.write_str("ExchangeVerified"),
            RepairDisposition::CannotExchange(why) => write!(f, "CannotExchange({why:?})"),
            RepairDisposition::Retire => f.write_str("Retire"),
        }
    }
}

impl Copy for InputKind {}
impl Clone for InputKind {
    fn clone(&self) -> Self {
        *self
    }
}
impl PartialEq for InputKind {
    fn eq(&self, other: &Self) -> bool {
        crate::inputs::kind_tag(self) == crate::inputs::kind_tag(other)
    }
}
impl Eq for InputKind {}
impl PartialOrd for InputKind {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for InputKind {
    fn cmp(&self, other: &Self) -> Ordering {
        crate::inputs::kind_tag(self).cmp(&crate::inputs::kind_tag(other))
    }
}
impl fmt::Debug for InputKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            InputKind::Script => "Script",
            InputKind::Interpreter => "Interpreter",
            InputKind::CommandDir => "CommandDir",
            InputKind::HookEnv => "HookEnv",
            InputKind::Destination => "Destination",
            InputKind::Variable => "Variable",
            InputKind::Tool => "Tool",
            InputKind::Hook => "Hook",
            InputKind::WorkspaceFile => "WorkspaceFile",
        })
    }
}

impl Clone for AtomDigest {
    fn clone(&self) -> Self {
        Self {
            kind: self.kind,
            key: self.key.clone(),
            digest: self.digest,
        }
    }
}
impl PartialEq for AtomDigest {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind && self.key == other.key && self.digest == other.digest
    }
}
impl Eq for AtomDigest {}
impl fmt::Debug for AtomDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AtomDigest")
            .field("kind", &self.kind)
            .field("key", &self.key)
            .field("digest", &self.digest)
            .finish()
    }
}

impl Copy for DiffOp {}
impl Clone for DiffOp {
    fn clone(&self) -> Self {
        *self
    }
}
impl PartialEq for DiffOp {
    fn eq(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (DiffOp::Added, DiffOp::Added)
                | (DiffOp::Removed, DiffOp::Removed)
                | (DiffOp::Modified, DiffOp::Modified)
        )
    }
}
impl Eq for DiffOp {}
impl fmt::Debug for DiffOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            DiffOp::Added => "Added",
            DiffOp::Removed => "Removed",
            DiffOp::Modified => "Modified",
        })
    }
}

impl Clone for AtomDiff {
    fn clone(&self) -> Self {
        Self {
            kind: self.kind,
            key: self.key.clone(),
            op: self.op,
        }
    }
}
impl PartialEq for AtomDiff {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind && self.key == other.key && self.op == other.op
    }
}
impl Eq for AtomDiff {}
impl fmt::Debug for AtomDiff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AtomDiff")
            .field("kind", &self.kind)
            .field("key", &self.key)
            .field("op", &self.op)
            .finish()
    }
}

impl Clone for HookRecord {
    fn clone(&self) -> Self {
        Self {
            digest: self.digest,
            atoms: self.atoms.clone(),
        }
    }
}
impl PartialEq for HookRecord {
    fn eq(&self, other: &Self) -> bool {
        self.digest == other.digest && self.atoms == other.atoms
    }
}
impl Eq for HookRecord {}
impl fmt::Debug for HookRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HookRecord")
            .field("digest", &self.digest)
            .field("atoms", &self.atoms)
            .finish()
    }
}

impl Clone for DueReason {
    fn clone(&self) -> Self {
        match self {
            DueReason::Repair => DueReason::Repair,
            DueReason::Unrecorded => DueReason::Unrecorded,
            DueReason::Changed(diffs) => DueReason::Changed(diffs.clone()),
        }
    }
}
impl PartialEq for DueReason {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (DueReason::Repair, DueReason::Repair)
            | (DueReason::Unrecorded, DueReason::Unrecorded) => true,
            (DueReason::Changed(a), DueReason::Changed(b)) => a == b,
            (DueReason::Repair, _) | (DueReason::Unrecorded, _) | (DueReason::Changed(_), _) => {
                false
            }
        }
    }
}
impl Eq for DueReason {}
impl fmt::Debug for DueReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DueReason::Repair => f.write_str("Repair"),
            DueReason::Unrecorded => f.write_str("Unrecorded"),
            DueReason::Changed(diffs) => write!(f, "Changed({diffs:?})"),
        }
    }
}

impl Clone for HookDisposition {
    fn clone(&self) -> Self {
        match self {
            HookDisposition::UpToDate => HookDisposition::UpToDate,
            HookDisposition::Due(reason) => HookDisposition::Due(reason.clone()),
            HookDisposition::Blocked { failed_predecessor } => HookDisposition::Blocked {
                failed_predecessor: *failed_predecessor,
            },
        }
    }
}
impl PartialEq for HookDisposition {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (HookDisposition::UpToDate, HookDisposition::UpToDate) => true,
            (HookDisposition::Due(a), HookDisposition::Due(b)) => a == b,
            (
                HookDisposition::Blocked {
                    failed_predecessor: a,
                },
                HookDisposition::Blocked {
                    failed_predecessor: b,
                },
            ) => a == b,
            (HookDisposition::UpToDate, _)
            | (HookDisposition::Due(_), _)
            | (HookDisposition::Blocked { .. }, _) => false,
        }
    }
}
impl Eq for HookDisposition {}
impl fmt::Debug for HookDisposition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HookDisposition::UpToDate => f.write_str("UpToDate"),
            HookDisposition::Due(reason) => write!(f, "Due({reason:?})"),
            HookDisposition::Blocked { failed_predecessor } => {
                write!(f, "Blocked {{ failed_predecessor: {failed_predecessor} }}")
            }
        }
    }
}
