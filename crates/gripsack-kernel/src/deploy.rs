//! Spec: docs/spec/deploy.md
//!
//! The generation manifest and the decision for one destination: what a file
//! is (`identical`, `exactly`), what may be written where (`decide`), what may
//! be discarded (`known`), what stood at a path before Gripsack (`keeps`,
//! `carry`) and what a take-over evicts (`evicted`), the bits a copy is written with (`landing`, `written`), the
//! order of the work (`worklist`) and the root an object is stored under
//! (`area`). Nothing here touches the filesystem: the engine observes a
//! destination as a [`Live`] and performs what `converge` commands.
//!
//! Proved (proofs/Kernel/Deploy.lean): `decide` writes only into absence or
//! over an object that is `own`, `same`, the origin or exactly what the
//! switch takes over (`DEP-1`), and decides Nothing on its own result
//! (`DEP-2`); `carry` never changes an origin that is held (`DEP-4`); a file
//! adopted for its equal bytes is an origin, and an origin comes back
//! exactly (`DEP-59`); the work
//! list is `from ∪ to`, each destination once (`DEP-5`), what only `from` has
//! first (`DEP-11`); `landing` never adds a read or a write bit and `written`
//! has the entry's two bits (`DEP-9`); the private bit is identity and the
//! other bits are not (`DEP-10`); `area` is `Shared` exactly for a link
//! (`PRIV-2`).
//!
//! Aeneas shape: permission bits are taken apart as octal digits, by division
//! and remainder, so that the proofs are linear arithmetic; a loop body takes
//! its one decision from a helper.
use crate::ids::{DIGEST_BYTES, DestId, Digest};
use alloc::vec::Vec;

/// How an entry reaches its destination.
pub enum Mode {
    /// A link through `current/` into the store.
    Link,
    /// A real file with the object's bytes.
    Copy,
    /// The lines between Gripsack's markers in a file of the user's.
    Block,
    /// Some keys of a file whose other keys are a program's (#948). `object`
    /// is what they are wanted to hold.
    Patch,
    /// A real file with the object's bytes where nothing is; whatever is
    /// there later is the user's (#947).
    Seed,
    /// Nothing: what stood there is the origin (#947).
    Absent,
}

/// What stood at a destination, with all its permission bits.
pub struct Kept {
    pub object: Digest,
    pub perm: u16,
}

/// What a destination must be. `exec` is part of `object`; `private` is the
/// other bit of a file's identity (D-0037).
pub struct Entry {
    pub mode: Mode,
    pub object: Digest,
    pub exec: bool,
    pub private: bool,
    /// What stood there before Gripsack managed the path, from the ledger
    /// (D-0132). No switch changes it while the path is managed.
    pub origin: Option<Kept>,
    /// What this switch may replace there: consent, given for exactly this
    /// object (D-0045). It is of the switch and never carried.
    pub takeover: Option<Kept>,
}

/// What the ledger says of a path.
pub enum Held {
    /// Gripsack has not had the path: nothing is known of what stood there.
    Never,
    /// Nothing stood there.
    Absent,
    /// This stood there.
    Node(Kept),
}

/// A destination as observed, without following a link at it.
pub enum Live {
    Absent,
    /// The link whose target is this destination's path under `current/`.
    Stable,
    /// Any other link, or a regular file: its object and its twelve bits.
    Node {
        object: Digest,
        perm: u16,
    },
    /// A regular file holding the marked block or the owned keys, with the
    /// digest of what they hold.
    Span {
        digest: Digest,
    },
    /// A directory or a special file: never displaced.
    Other,
}

pub enum Action {
    Nothing,
    Install,
    Displace,
    Remove,
    /// Put back the origin.
    Restore(Kept),
    /// The origin cannot go back: record it.
    Unrestored(Kept),
    Drift,
}

/// How an apply of a manifest equal to the current one settles (#805, #789).
pub enum Settle {
    /// Every destination is `Nothing`: no converge, no hooks forgotten.
    Unchanged,
    /// At least one destination writes (`Install`, `Displace`, `Remove` or
    /// `Restore`): converge repairs and every hook runs again.
    Repair,
    /// No destination writes, and at least one is `Drift` or `Unrestored`:
    /// report the drift without converging or forgetting hook records.
    Drifted,
}

/// The two roots of the store (store.md, "Shared and private").
pub enum Area {
    /// `store/`: what a link in `$HOME` resolves to.
    Shared,
    /// `private/`: every other object.
    Private,
}

/// One destination of a manifest.
pub struct Slot {
    pub dest: DestId,
    pub entry: Entry,
}

/// `generations/N/manifest` as the kernel reads it: destination → entry,
/// strictly ascending, and everything else the generation records as one
/// digest. Raw slots cannot enter a decision without admission.
pub struct Manifest {
    slots: Vec<Slot>,
    rest: Digest,
    vacant: bool,
}

/// claim: PRIV-2
/// The root an entry's object is published under. What came out of a
/// destination has no mode and is always `Private`.
pub fn area(mode: Mode) -> Area {
    match mode {
        Mode::Link => Area::Shared,
        Mode::Copy | Mode::Block | Mode::Patch | Mode::Seed | Mode::Absent => Area::Private,
    }
}

// ---- permission bits ------------------------------------------------------

/// No bit for group or others: the two low octal digits are zero.
pub fn private(perm: u16) -> bool {
    perm / 64 * 64 == perm
}

/// Any of the three execute bits.
pub fn executable(perm: u16) -> bool {
    perm % 2 == 1 || perm / 8 % 2 == 1 || perm / 64 % 2 == 1
}

/// The bits of an identity: `0644`, `0755`, `0600` or `0700`.
pub fn bits(exec: bool, private: bool) -> u16 {
    if private {
        if exec { 0o700 } else { 0o600 }
    } else if exec {
        0o755
    } else {
        0o644
    }
}

/// One class of a standing file, user, group or others, as its octal digit:
/// read and write stay; a plain file runs nowhere, and an executable one also
/// where it can be read.
fn class(rwx: u16, exec: bool) -> u16 {
    let rw = rwx - rwx % 2;
    if !exec {
        rw
    } else if rwx >= 4 {
        rw + 1
    } else {
        rwx
    }
}

/// claim: DEP-9
/// The bits of a copy that replaces `standing`: `0644` or `0755` into
/// absence, else the standing bits with execution set by the object's kind.
/// Never a read or a write bit more.
pub fn landing(standing: Option<u16>, exec: bool) -> u16 {
    match standing {
        None => bits(exec, false),
        Some(perm) => {
            let user = class(perm / 64 % 8, exec);
            let group = class(perm / 8 % 8, exec);
            let others = class(perm % 8, exec);
            perm / 512 * 512 + user * 64 + group * 8 + others
        }
    }
}

/// claim: DEP-9
/// The bits converge writes a copy with: `landing` when that has the entry's
/// two bits, else exactly `bits`.
pub fn written(to: &Entry, standing: Option<u16>) -> u16 {
    let landed = landing(standing, to.exec);
    if executable(landed) == to.exec && private(landed) == to.private {
        landed
    } else {
        bits(to.exec, to.private)
    }
}

/// claim: DEP-9
/// Clear exactly the write bit for others, before computing adoption permissions.
/// The original mode, not this mode, belongs in any displacement record.
pub fn adoption_base(perm: u16) -> u16 {
    perm - (perm / 2 % 2) * 2
}

/// The private bit to stage for an admitted copy. A matching unmanaged
/// file only needs admission when the landing, or the declared privacy,
/// changes its mode. Managed edits require explicit takeover. `perm` is the
/// witnessed preimage.
pub fn copy_admission(
    first: bool,
    same_bytes: bool,
    takeover: bool,
    perm: u16,
    exec: bool,
    declared: bool,
) -> Option<bool> {
    let landed = landing(Some(adoption_base(perm)), exec);
    let closes = declared && !private(perm);
    if takeover || first && same_bytes && (landed != perm || executable(perm) != exec || closes) {
        Some(declared || private(landed))
    } else {
        None
    }
}

/// The standing mode used by `written` for this switch.
pub fn copy_base(to: &Entry, standing: Option<u16>) -> Option<u16> {
    match standing {
        Some(perm) if to.takeover.is_some() => Some(adoption_base(perm)),
        other => other,
    }
}

// ---- what a live object is ------------------------------------------------

/// A `Node` *is* an entry: the entry's object, which includes the executable
/// bit, and its private bit. No other bit is read.
pub fn identical(entry: &Entry, live: &Live) -> bool {
    match live {
        Live::Node { object, perm } => entry.object.same(object) && private(*perm) == entry.private,
        Live::Absent | Live::Stable | Live::Span { .. } | Live::Other => false,
    }
}

/// A `Node` is *exactly* a `Kept`: its object and all twelve of its bits.
pub fn exactly(kept: &Kept, live: &Live) -> bool {
    match live {
        Live::Node { object, perm } => kept.object.same(object) && kept.perm == *perm,
        Live::Absent | Live::Stable | Live::Span { .. } | Live::Other => false,
    }
}

/// Gripsack's: the stable link, a node that is `from`, or `from`'s block.
pub fn own(from: Option<&Entry>, live: &Live) -> bool {
    match live {
        Live::Stable => true,
        Live::Node { .. } => match from {
            Some(from) => identical(from, live),
            None => false,
        },
        Live::Span { digest } => match from {
            Some(from) => from.object.same(digest),
            None => false,
        },
        Live::Absent | Live::Other => false,
    }
}

/// Already what `to` asks for.
pub fn met(to: &Entry, live: &Live) -> bool {
    match to.mode {
        Mode::Link => match live {
            Live::Stable => true,
            Live::Absent | Live::Node { .. } | Live::Span { .. } | Live::Other => false,
        },
        Mode::Copy => identical(to, live),
        Mode::Block | Mode::Patch => match live {
            Live::Span { digest } => to.object.same(digest),
            Live::Absent | Live::Stable | Live::Node { .. } | Live::Other => false,
        },
        // The stable link is Gripsack's, from when the path was a link.
        Mode::Seed => match live {
            Live::Node { .. } | Live::Span { .. } | Live::Other => true,
            Live::Absent | Live::Stable => false,
        },
        Mode::Absent => absent(live),
    }
}

/// Nothing stands at the destination.
pub fn absent(live: &Live) -> bool {
    match live {
        Live::Absent => true,
        Live::Stable | Live::Node { .. } | Live::Span { .. } | Live::Other => false,
    }
}

fn is(kept: &Option<Kept>, live: &Live) -> bool {
    match kept {
        Some(kept) => exactly(kept, live),
        None => false,
    }
}

/// Exactly what the entry has a name for: its origin, or what the switch
/// takes over.
fn taken(entry: &Entry, live: &Live) -> bool {
    is(&entry.origin, live) || is(&entry.takeover, live)
}

// ---- the decision ---------------------------------------------------------

/// claim: DEP-1
/// claim: DEP-2
/// claim: DEP-10
/// The table of deploy.md: the first row that applies decides. There is no
/// consent argument: a foreign object is displaced only when it is exactly
/// what `to` names.
pub fn decide(from: Option<&Entry>, to: Option<&Entry>, live: &Live) -> Action {
    match to {
        Some(to) => {
            if met(to, live) {
                Action::Nothing
            } else if absent(live) || own(from, live) || identical(to, live) {
                Action::Install
            } else if taken(to, live) {
                Action::Displace
            } else {
                Action::Drift
            }
        }
        None => match from {
            None => Action::Nothing,
            Some(old) => match &old.origin {
                None => {
                    if own(from, live) {
                        Action::Remove
                    } else {
                        Action::Nothing
                    }
                }
                Some(kept) => {
                    if exactly(kept, live) {
                        Action::Nothing
                    } else if absent(live) || own(from, live) {
                        Action::Restore(Kept {
                            object: kept.object,
                            perm: kept.perm,
                        })
                    } else {
                        Action::Unrestored(Kept {
                            object: kept.object,
                            perm: kept.perm,
                        })
                    }
                }
            },
        },
    }
}

/// What the switch takes over is exchanged even when it is the entry by its
/// identity (bytes, exec, privacy): a first adoption can have to change bits
/// that are no part of that.
pub fn switch_action(from: Option<&Entry>, to: Option<&Entry>, live: &Live) -> Action {
    if let Some(entry) = to
        && is(&entry.takeover, live)
    {
        return Action::Displace;
    }
    decide(from, to, live)
}

fn block(entry: Option<&Entry>) -> bool {
    match entry {
        Some(entry) => match entry.mode {
            Mode::Block | Mode::Patch => true,
            Mode::Link | Mode::Copy | Mode::Seed | Mode::Absent => false,
        },
        None => false,
    }
}

/// `out` is the entry, or exactly the entry's origin.
fn named(entry: Option<&Entry>, out: &Live) -> bool {
    match entry {
        Some(entry) => identical(entry, out) || is(&entry.origin, out),
        None => false,
    }
}

/// `out` is exactly what the switch to `to` takes over: it has its record.
fn consented(to: Option<&Entry>, out: &Live) -> bool {
    match to {
        Some(to) => is(&to.takeover, out),
        None => false,
    }
}

/// claim: DEP-7
/// What came out of a destination may be discarded: it is `own`, `same`,
/// exactly the origin, or exactly what this switch takes over. What `from`
/// took over is of an earlier switch and vouches for nothing. At a `Block`
/// destination the file is the user's and nothing is known.
pub fn known(from: Option<&Entry>, to: Option<&Entry>, out: &Live) -> bool {
    if block(from) || block(to) {
        return false;
    }
    match out {
        Live::Stable => true,
        Live::Node { .. } => named(from, out) || named(to, out) || consented(to, out),
        Live::Absent | Live::Span { .. } | Live::Other => false,
    }
}

/// claim: DEP-62
/// What a take-over evicts: consented to, and not the origin, so nothing else
/// names it. It gets a record (D-0044). The first take-over of a path is of
/// its origin, and evicts nothing.
pub fn evicted(to: Option<&Entry>) -> Option<Kept> {
    match to {
        Some(to) => match &to.takeover {
            Some(kept) => {
                if same_kept(&to.origin, kept) {
                    None
                } else {
                    Some(Kept {
                        object: kept.object,
                        perm: kept.perm,
                    })
                }
            }
            None => None,
        },
        None => None,
    }
}

fn same_kept(a: &Option<Kept>, b: &Kept) -> bool {
    match a {
        Some(a) => a.object.same(&b.object) && a.perm == b.perm,
        None => false,
    }
}

/// claim: DEP-59
/// What stands at a path Gripsack never had is its origin when the switch
/// goes ahead over it without consent: its bytes are the entry's, and it was
/// there before Gripsack all the same. With consent `action` is Drift first,
/// and what is taken over is the origin. What is `own` is Gripsack's and was
/// never the user's.
pub fn keeps(held: &Held, from: Option<&Entry>, live: &Live, action: &Action) -> bool {
    if own(from, live) {
        return false;
    }
    match live {
        Live::Node { .. } => match held {
            Held::Absent | Held::Node(_) => false,
            Held::Never => match action {
                Action::Nothing | Action::Install => true,
                Action::Displace
                | Action::Remove
                | Action::Restore(_)
                | Action::Unrestored(_)
                | Action::Drift => false,
            },
        },
        Live::Absent | Live::Stable | Live::Span { .. } | Live::Other => false,
    }
}

/// claim: DEP-66
/// Whether Gripsack has the path once the switch is over. A seed that found
/// something there does not: the path stays the user's, and leaving it does
/// nothing.
pub fn enters(to: &Entry, held: &Held, action: &Action) -> bool {
    match to.mode {
        Mode::Link | Mode::Copy | Mode::Block | Mode::Patch | Mode::Absent => true,
        Mode::Seed => match held {
            Held::Absent | Held::Node(_) => true,
            Held::Never => match action {
                Action::Nothing => false,
                Action::Install
                | Action::Displace
                | Action::Remove
                | Action::Restore(_)
                | Action::Unrestored(_)
                | Action::Drift => true,
            },
        },
    }
}

/// claim: DEP-4
/// An origin that is held is the entry's, whatever the switch: an update, a
/// second take-over and a rollback alike. A path Gripsack never had keeps
/// what stage gave it.
pub fn carry(held: Held, to: Entry) -> Entry {
    let origin = match held {
        Held::Never => to.origin,
        Held::Absent => None,
        Held::Node(kept) => Some(kept),
    };
    Entry {
        mode: to.mode,
        object: to.object,
        exec: to.exec,
        private: to.private,
        origin,
        takeover: to.takeover,
    }
}

// ---- the manifest ---------------------------------------------------------

/// Destinations strictly ascending, hence each once.
pub fn ascending(slots: &[Slot]) -> bool {
    let mut i = 1;
    while i < slots.len() {
        if slots[i - 1].dest.value() >= slots[i].dest.value() {
            return false;
        }
        i += 1;
    }
    true
}

/// The slot of `dest`, if it has one.
fn position(slots: &[Slot], dest: DestId) -> Option<usize> {
    let mut i = 0;
    while i < slots.len() {
        if slots[i].dest.same(dest) {
            return Some(i);
        }
        i += 1;
    }
    None
}

impl Manifest {
    /// Admit slots whose destinations strictly ascend; `rest` is the digest of
    /// the generation's tools, hooks, environment name and download mirrors.
    pub fn new(slots: Vec<Slot>, rest: Digest) -> Option<Self> {
        if ascending(&slots) {
            Some(Self {
                slots,
                rest,
                vacant: false,
            })
        } else {
            None
        }
    }

    /// The manifest of no generation: what `pending` names as `0`. It is not
    /// the same as a generation without destinations.
    pub fn vacant() -> Self {
        Self {
            slots: Vec::new(),
            rest: Digest::from_bytes([0; DIGEST_BYTES]),
            vacant: true,
        }
    }

    pub fn is_vacant(&self) -> bool {
        self.vacant
    }

    pub fn slots(&self) -> &[Slot] {
        &self.slots
    }

    pub fn rest(&self) -> &Digest {
        &self.rest
    }

    /// What the manifest asks of `dest`.
    pub fn entry(&self, dest: DestId) -> Option<&Entry> {
        match position(&self.slots, dest) {
            Some(i) => Some(&self.slots[i].entry),
            None => None,
        }
    }
}

fn lacks(slots: &[Slot], dest: DestId) -> bool {
    position(slots, dest).is_none()
}

/// Advance `j` in a strictly ascending `Slot` slice until `slots[j].dest >= target`
/// or `j == slots.len()` (`#863`).
pub(crate) fn advance_slot_index(slots: &[Slot], mut j: usize, target: u32) -> usize {
    while j < slots.len() && slots[j].dest.value() < target {
        j += 1;
    }
    j
}

/// O(|F| + |T|) two-pointer merge worklist for strictly ascending manifests (`#863`).
fn worklist_sorted(from: &[Slot], to: &[Slot]) -> Vec<DestId> {
    let mut out: Vec<DestId> = Vec::new();
    let mut i = 0;
    let mut j = 0;
    while i < from.len() {
        let dest = from[i].dest;
        j = advance_slot_index(to, j, dest.value());
        let absent = if j < to.len() {
            !to[j].dest.same(dest)
        } else {
            true
        };
        if absent {
            out.push(dest);
        }
        i += 1;
    }
    let mut k = 0;
    while k < to.len() {
        out.push(to[k].dest);
        k += 1;
    }
    out
}

fn worklist_linear(from: &Manifest, to: &Manifest) -> Vec<DestId> {
    let mut out: Vec<DestId> = Vec::new();
    let mut i = 0;
    while i < from.slots.len() {
        let dest = from.slots[i].dest;
        if lacks(&to.slots, dest) {
            out.push(dest);
        }
        i += 1;
    }
    let mut j = 0;
    while j < to.slots.len() {
        out.push(to.slots[j].dest);
        j += 1;
    }
    out
}

/// claim: DEP-5
/// claim: DEP-11
/// Every destination of `from` or `to`, a link in both included (D-0046).
/// What only `from` has comes first, so a path whose spelling or kind changed
/// is withdrawn before it is installed.
pub fn worklist(from: &Manifest, to: &Manifest) -> Vec<DestId> {
    if ascending(&from.slots) && ascending(&to.slots) {
        worklist_sorted(&from.slots, &to.slots)
    } else {
        worklist_linear(from, to)
    }
}

fn same_mode(a: &Mode, b: &Mode) -> bool {
    match (a, b) {
        (Mode::Link, Mode::Link)
        | (Mode::Copy, Mode::Copy)
        | (Mode::Block, Mode::Block)
        | (Mode::Patch, Mode::Patch)
        | (Mode::Seed, Mode::Seed)
        | (Mode::Absent, Mode::Absent) => true,
        (Mode::Link, Mode::Copy | Mode::Block | Mode::Patch | Mode::Seed | Mode::Absent)
        | (Mode::Copy, Mode::Link | Mode::Block | Mode::Patch | Mode::Seed | Mode::Absent)
        | (Mode::Block, Mode::Link | Mode::Copy | Mode::Patch | Mode::Seed | Mode::Absent)
        | (Mode::Patch, Mode::Link | Mode::Copy | Mode::Block | Mode::Seed | Mode::Absent)
        | (Mode::Seed, Mode::Link | Mode::Copy | Mode::Block | Mode::Patch | Mode::Absent)
        | (Mode::Absent, Mode::Link | Mode::Copy | Mode::Block | Mode::Patch | Mode::Seed) => false,
    }
}

fn same_node(a: &Option<Kept>, b: &Option<Kept>) -> bool {
    match b {
        Some(b) => same_kept(a, b),
        None => a.is_none(),
    }
}

impl Entry {
    /// Field by field: the mode, the object, the two bits, the origin and the
    /// take-over with all their bits.
    pub fn same(&self, other: &Entry) -> bool {
        same_mode(&self.mode, &other.mode)
            && self.object.same(&other.object)
            && self.exec == other.exec
            && self.private == other.private
            && same_node(&self.origin, &other.origin)
            && same_node(&self.takeover, &other.takeover)
    }
}

fn same_slot(a: &Slot, b: &Slot) -> bool {
    a.dest.same(b.dest) && a.entry.same(&b.entry)
}

/// claim: DEP-48
/// Classify the actions observed for an equal manifest: `Repair` when any
/// object of the current generation is missing (`#575`) or when some action
/// writes (`Install`, `Displace`, `Remove` or `Restore`), `Drifted` iff none
/// writes and some is `Drift` or `Unrestored`, else `Unchanged`.
pub fn settle(actions: &[Action], missing_current_objects: bool) -> Settle {
    if missing_current_objects {
        return Settle::Repair;
    }
    let mut drifted = false;
    let mut i = 0usize;
    while let Some(action) = actions.get(i) {
        match action {
            Action::Install | Action::Displace | Action::Remove | Action::Restore(_) => {
                return Settle::Repair;
            }
            Action::Drift | Action::Unrestored(_) => {
                drifted = true;
            }
            Action::Nothing => {}
        }
        i = i.saturating_add(1);
    }
    if drifted {
        Settle::Drifted
    } else {
        Settle::Unchanged
    }
}

/// claim: DEP-28
/// Two manifests ask for the same generation: every destination and entry,
/// and the rest. An equal manifest creates no generation (`T7`).
pub fn same(a: &Manifest, b: &Manifest) -> bool {
    if a.vacant != b.vacant || !a.rest.same(&b.rest) || a.slots.len() != b.slots.len() {
        return false;
    }
    let mut i = 0;
    while i < a.slots.len() {
        if !same_slot(&a.slots[i], &b.slots[i]) {
            return false;
        }
        i += 1;
    }
    true
}

/// claim: DEP-58
/// The destinations whose slot differs between `from` and `to`, or that exist
/// on one side only, in strictly ascending order, each once (`#793`, `#794`).
/// Empty iff the two slot lists are equal (`same`'s slot half).
pub fn changed(from: &Manifest, to: &Manifest) -> Vec<DestId> {
    let mut out: Vec<DestId> = Vec::new();
    let mut i: usize = 0;
    let mut j: usize = 0;
    while i < from.slots.len() && j < to.slots.len() {
        let fd = from.slots[i].dest;
        let td = to.slots[j].dest;
        if fd.value() < td.value() {
            out.push(fd);
            i += 1;
        } else if td.value() < fd.value() {
            out.push(td);
            j += 1;
        } else {
            if !same_slot(&from.slots[i], &to.slots[j]) {
                out.push(fd);
            }
            i += 1;
            j += 1;
        }
    }
    while i < from.slots.len() {
        out.push(from.slots[i].dest);
        i += 1;
    }
    while j < to.slots.len() {
        out.push(to.slots[j].dest);
        j += 1;
    }
    out
}
