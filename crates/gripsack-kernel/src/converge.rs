//! Spec: docs/spec/deploy.md
//!
//! The converge machine: `start` takes the two manifests, `step` takes the
//! result of the last command and returns the next one. The engine's driver
//! performs each command with one port call and decides nothing. The machine
//! holds no consent and nothing it could not compute again: after a crash,
//! `start` over the same two manifests walks the same work list.
//!
//! One destination at a time, in the order of `deploy::worklist`:
//!
//! - `Observe`. A temporary found beside the destination is examined first.
//! - `Record` of what `from` displaced and `to` does not carry, before
//!   anything else is done there.
//! - `deploy::decide`, then `Create` into absence, `Exchange` over an object,
//!   `Withdraw`, or `Splice` for a block; a report for Drift and Unrestored.
//! - What an exchange or a withdraw returns is examined: `Discard` when it is
//!   `deploy::known`, `Keep` and a report otherwise.
//!
//! After the last destination: `Sync`, `ForgetHooks` when the converge
//! started from no generation, `Announce`, `ClearPending`, `Halt`.
//!
//! Proved (proofs/Kernel/Converge/), each for one call of `step`, for every
//! state and event, the unreachable ones included: `Discard` only for what is
//! known, or for what a splice read or wrote (`step_discards_only_known`); no
//! destination is left, no Unrestored or Raced report is made and no block is
//! cut out before the `Record` of what is owed (`step_records_before_leaving`);
//! `ClearPending` only in answer to `Announce`, and that only after `Sync`
//! (`step_clears_after_sync`); a write is the one `decide` chose for the
//! destination as it was just observed, with the bits `written` gives or the
//! bits that were displaced (`step_writes_as_decided`). Whole runs are not
//! proved here: `T1` to `T3` are TLC's (models/Lifecycle.tla) until 1.4.
use crate::deploy::{
    Action, Entry, Kept, Live, Manifest, Mode, absent, copy_base, dropped, exactly, known,
    switch_action, worklist, written,
};
use crate::ids::{DestId, Digest};
use alloc::vec::Vec;

/// Where a destination's temporary goes.
pub enum Slot {
    /// The name the switch planned for this destination, recorded in `pending`.
    Planned,
    /// A fresh name, with a receipt of its own.
    Fresh,
}

/// claim: DEP-42
/// The planned name is used exactly when the switch planned one and nothing
/// stands under it; an occupied name is never used.
pub fn slot(planned: bool, vacant: bool) -> Slot {
    if planned && vacant {
        Slot::Planned
    } else {
        Slot::Fresh
    }
}

/// How often a destination is observed again after `Exists` or `Missing`.
pub const RETRIES: u8 = 3;

/// What a temporary is given before it is renamed or exchanged into place.
pub enum Fill {
    /// The stable link: the destination's own path under `current/`.
    Link,
    /// This object, a file or a link by its kind, with these twelve bits: a
    /// copy with the bits `written` gives, or what was displaced as it stood.
    Node { object: Digest, perm: u16 },
}

/// What a splice does between the markers.
pub enum Cut {
    /// `block::upsert` of the entry's content.
    Upsert,
    /// `block::remove`.
    Remove,
}

/// What `Report` says about a destination.
pub enum Note {
    /// A foreign object stands there and is left (`E0501`).
    Drift,
    /// What was displaced there could not be put back (`W0512`).
    Unrestored,
    /// The destination changed under every attempt.
    Raced,
    /// An object nobody expected came out and is kept (`W0510`).
    Displaced,
}

/// How a converge ended.
pub enum End {
    /// `pending` is removed.
    Settled,
    /// An effect failed: `pending` stands and recovery converges again.
    Failed,
    /// An event the state did not expect: a defect in the driver.
    Refused,
}

pub enum Command {
    /// The live object, and what the temporary's name holds if it is taken.
    Observe(DestId),
    /// Write `roots/displaced/NAME` for an object a manifest already names.
    Record(DestId, Kept),
    Report(DestId, Note),
    /// `rename_noreplace` of the temporary.
    Create(DestId, Fill),
    /// Temporary ↔ destination.
    Exchange(DestId, Fill),
    /// Rename the destination to the temporary.
    Withdraw(DestId),
    /// Read, splice, write a temporary with the bits that were read, exchange.
    Splice(DestId, Cut),
    /// Exchange the temporary and the destination back after a splice.
    Revert(DestId),
    /// Remove the temporary.
    Discard(DestId),
    /// Publish the temporary under `private/`, record it, then remove it.
    Keep(DestId),
    /// Every directory converge wrote in.
    Sync,
    /// Remove every `hooks/NAME`.
    ForgetHooks,
    /// One warning for each record of the generation being entered.
    Announce,
    /// Remove `pending` and sync the state directory.
    ClearPending,
    Halt(End),
}

pub enum Event {
    Observed {
        live: Live,
        temporary: Option<Live>,
    },
    Created,
    /// The destination was not absent.
    Exists,
    /// What the exchange returned: it is in the temporary.
    Exchanged(Live),
    /// What the withdraw returned: it is in the temporary.
    Withdrawn(Live),
    /// The destination was absent.
    Missing,
    /// A splice exchanged: what it read, what it wrote and what came out.
    Spliced {
        read: Kept,
        wrote: Kept,
        out: Live,
    },
    /// What the exchange back returned, and whether it is, by identity, the
    /// file the splice wrote.
    Reverted {
        out: Live,
        ours: bool,
    },
    /// `Keep` or `Record` is durable.
    Stored,
    Synced,
    /// `Discard`, `Report`, `ForgetHooks`, `Announce` or `ClearPending` is done.
    Done,
    /// The effect failed.
    Failed,
}

/// One destination of the work list with what each manifest asks of it.
pub struct Turn {
    pub dest: DestId,
    pub from: Option<Entry>,
    pub to: Option<Entry>,
}

/// What follows an acknowledgement.
pub enum Then {
    /// The next destination.
    Next,
    /// This destination, observed again.
    Again,
}

/// The command that is out.
pub enum Phase {
    Observing,
    Recording,
    Creating,
    /// `Exchange` or `Withdraw`.
    Taking,
    Splicing,
    /// `Revert`, with what the splice wrote.
    Reverting(Kept),
    Discarding(Then),
    /// `Keep`; a `Report` follows.
    Keeping(Then),
    Reporting(Then),
    Syncing,
    Forgetting,
    Announcing,
    Clearing,
    Halted(End),
}

pub struct Converge {
    work: Vec<Turn>,
    /// The destination whose turn it is.
    next: usize,
    /// How often it was observed again.
    retries: u8,
    /// What is owed there has its record.
    recorded: bool,
    /// The converge started from no generation.
    forget: bool,
    phase: Phase,
}

impl Converge {
    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// The destination whose turn it is, if the list has not ended.
    pub fn turn(&self) -> Option<&Turn> {
        if self.next < self.work.len() {
            Some(&self.work[self.next])
        } else {
            None
        }
    }
}

fn held(entry: Option<&Entry>) -> Option<Entry> {
    let mut out = None;
    if let Some(entry) = entry {
        out = Some(*entry);
    }
    out
}

fn asked(entry: &Option<Entry>) -> Option<&Entry> {
    match entry {
        Some(entry) => Some(entry),
        None => None,
    }
}

/// O(|F| + |T|) two-pointer merge producing the exact turns of `from` -> `to`
/// when both manifests are strictly ascending by `DestId` (`#863`).
fn turns_sorted(from: &[crate::deploy::Slot], to: &[crate::deploy::Slot]) -> Vec<Turn> {
    let mut out: Vec<Turn> = Vec::new();
    let mut i = 0;
    let mut j = 0;
    while i < from.len() {
        let dest = from[i].dest;
        j = crate::deploy::advance_slot_index(to, j, dest.value());
        let absent = if j < to.len() {
            !to[j].dest.same(dest)
        } else {
            true
        };
        if absent {
            out.push(Turn {
                dest,
                from: Some(from[i].entry),
                to: None,
            });
        }
        i += 1;
    }
    let mut fi = 0;
    let mut tj = 0;
    while tj < to.len() {
        let dest = to[tj].dest;
        fi = crate::deploy::advance_slot_index(from, fi, dest.value());
        let from_entry = if fi < from.len() && from[fi].dest.same(dest) {
            Some(from[fi].entry)
        } else {
            None
        };
        out.push(Turn {
            dest,
            from: from_entry,
            to: Some(to[tj].entry),
        });
        tj += 1;
    }
    out
}

fn turns_linear(from: &Manifest, to: &Manifest) -> Vec<Turn> {
    let list = worklist(from, to);
    let mut out: Vec<Turn> = Vec::new();
    let mut i = 0;
    while i < list.len() {
        let dest = list[i];
        out.push(Turn {
            dest,
            from: held(from.entry(dest)),
            to: held(to.entry(dest)),
        });
        i += 1;
    }
    out
}

/// The work list with what each manifest asks of every destination.
pub fn turns(from: &Manifest, to: &Manifest) -> Vec<Turn> {
    let from_slots = from.slots();
    let to_slots = to.slots();
    if crate::deploy::ascending(from_slots) && crate::deploy::ascending(to_slots) {
        turns_sorted(from_slots, to_slots)
    } else {
        turns_linear(from, to)
    }
}

/// No consent is passed: it is `displaced` in `to`.
pub fn start(from: Manifest, to: Manifest) -> (Converge, Command) {
    enter(Converge {
        work: turns(&from, &to),
        next: 0,
        retries: 0,
        recorded: false,
        forget: from.is_vacant(),
        phase: Phase::Observing,
    })
}

/// The turn of the destination at `next`, or the end of the list.
fn enter(state: Converge) -> (Converge, Command) {
    if state.next < state.work.len() {
        let dest = state.work[state.next].dest;
        (
            Converge {
                retries: 0,
                recorded: false,
                phase: Phase::Observing,
                ..state
            },
            Command::Observe(dest),
        )
    } else {
        (set(state, Phase::Syncing), Command::Sync)
    }
}

fn set(state: Converge, phase: Phase) -> Converge {
    Converge { phase, ..state }
}

fn halt(state: Converge, end: End) -> (Converge, Command) {
    (set(state, Phase::Halted(end)), Command::Halt(end))
}

fn record(state: Converge, dest: DestId, kept: Kept) -> (Converge, Command) {
    (set(state, Phase::Recording), Command::Record(dest, kept))
}

fn report(state: Converge, dest: DestId, note: Note, then: Then) -> (Converge, Command) {
    (
        set(state, Phase::Reporting(then)),
        Command::Report(dest, note),
    )
}

/// What `from` displaced there and `to` does not carry.
pub fn forsaken(turn: &Turn) -> Option<Kept> {
    match &turn.to {
        Some(_) => dropped(asked(&turn.from), asked(&turn.to)),
        None => match &turn.from {
            Some(from) => from.displaced,
            None => None,
        },
    }
}

/// What is still owed a record: nothing once the turn has its record.
fn outstanding(state: &Converge, owed: Option<Kept>) -> Option<Kept> {
    if state.recorded { None } else { owed }
}

/// The destination after this one, or the end of the list.
fn advance(state: Converge) -> (Converge, Command) {
    if state.next < state.work.len() {
        let next = state.next + 1;
        enter(Converge { next, ..state })
    } else {
        halt(state, End::Refused)
    }
}

/// claim: DEP-7
/// The next destination. What `to` dropped has its record first.
fn leave(state: Converge, turn: &Turn) -> (Converge, Command) {
    match outstanding(&state, dropped(asked(&turn.from), asked(&turn.to))) {
        Some(kept) => record(state, turn.dest, kept),
        None => advance(state),
    }
}

/// claim: DEP-7
/// Observe the destination once more, or give up on it: what `from`
/// displaced there and nothing carries has its record first.
fn again(state: Converge, turn: &Turn) -> (Converge, Command) {
    if state.retries < RETRIES {
        let retries = state.retries + 1;
        return (
            Converge {
                retries,
                phase: Phase::Observing,
                ..state
            },
            Command::Observe(turn.dest),
        );
    }
    match outstanding(&state, forsaken(turn)) {
        Some(kept) => record(state, turn.dest, kept),
        None => report(state, turn.dest, Note::Raced, Then::Next),
    }
}

fn follow(state: Converge, turn: &Turn, then: Then) -> (Converge, Command) {
    match then {
        Then::Next => leave(state, turn),
        Then::Again => again(state, turn),
    }
}

/// claim: DEP-7
/// What came out of the destination, or what its temporary was found
/// holding: discarded only when it is known.
fn examine(state: Converge, turn: &Turn, out: &Live, then: Then) -> (Converge, Command) {
    if known(asked(&turn.from), asked(&turn.to), out) {
        (
            set(state, Phase::Discarding(then)),
            Command::Discard(turn.dest),
        )
    } else {
        (set(state, Phase::Keeping(then)), Command::Keep(turn.dest))
    }
}

/// The bits of the file a copy replaces.
fn standing(live: &Live) -> Option<u16> {
    match live {
        Live::Node { perm, .. } => Some(*perm),
        Live::Absent | Live::Stable | Live::Span { .. } | Live::Other => None,
    }
}

/// Into absence by `Create`, over an object by `Exchange`: one step either
/// way, so a restore is never owed (D-0044).
fn put(state: Converge, dest: DestId, live: &Live, fill: Fill) -> (Converge, Command) {
    if absent(live) {
        (set(state, Phase::Creating), Command::Create(dest, fill))
    } else {
        (set(state, Phase::Taking), Command::Exchange(dest, fill))
    }
}

fn splice(state: Converge, dest: DestId, cut: Cut) -> (Converge, Command) {
    (set(state, Phase::Splicing), Command::Splice(dest, cut))
}

/// The destination as `to` asks for it.
fn install(state: Converge, dest: DestId, to: &Entry, live: &Live) -> (Converge, Command) {
    match to.mode {
        Mode::Block => splice(state, dest, Cut::Upsert),
        Mode::Link => put(state, dest, live, Fill::Link),
        Mode::Copy => {
            let perm = written(to, copy_base(to, standing(live)));
            put(
                state,
                dest,
                live,
                Fill::Node {
                    object: to.object,
                    perm,
                },
            )
        }
    }
}

/// A file stands at a destination where `from` is a block. The file is the
/// user's: what `from` displaced cannot be exchanged in over it.
fn occupied(turn: &Turn, live: &Live) -> bool {
    match &turn.from {
        None => false,
        Some(from) => match from.mode {
            Mode::Link | Mode::Copy => false,
            Mode::Block => !absent(live),
        },
    }
}

/// What the action owes a record before anything else is done. Unrestored
/// forsakes what `from` displaced, and so does a restore that cannot put it
/// back over the user's file; any other action owes what `to` dropped.
fn owed(turn: &Turn, action: &Action, live: &Live) -> Option<Kept> {
    match action {
        Action::Unrestored(_) => forsaken(turn),
        Action::Restore(_) => {
            if occupied(turn, live) {
                forsaken(turn)
            } else {
                dropped(asked(&turn.from), asked(&turn.to))
            }
        }
        Action::Nothing | Action::Install | Action::Displace | Action::Remove | Action::Drift => {
            dropped(asked(&turn.from), asked(&turn.to))
        }
    }
}

/// claim: DEP-7
/// The destination was observed and no temporary stands beside it: record
/// what is owed, then do what `decide` says. A restore is one `Create` or one
/// `Exchange` with all twelve bits; where a block stood in a file of the
/// user's, the block is cut out and what was displaced stays under its record.
fn act(state: Converge, turn: &Turn, live: &Live) -> (Converge, Command) {
    let action = switch_action(asked(&turn.from), asked(&turn.to), live);
    match outstanding(&state, owed(turn, &action, live)) {
        Some(kept) => record(state, turn.dest, kept),
        None => perform(state, turn, &action, live),
    }
}

/// What `decide` says, as one command.
fn perform(state: Converge, turn: &Turn, action: &Action, live: &Live) -> (Converge, Command) {
    match action {
        Action::Nothing => leave(state, turn),
        Action::Drift => report(state, turn.dest, Note::Drift, Then::Next),
        Action::Unrestored(_) => report(state, turn.dest, Note::Unrestored, Then::Next),
        Action::Install | Action::Displace => match &turn.to {
            Some(to) => install(state, turn.dest, to, live),
            None => halt(state, End::Refused),
        },
        Action::Remove => match &turn.from {
            Some(from) => match from.mode {
                Mode::Block => splice(state, turn.dest, Cut::Remove),
                Mode::Link | Mode::Copy => {
                    (set(state, Phase::Taking), Command::Withdraw(turn.dest))
                }
            },
            None => halt(state, End::Refused),
        },
        Action::Restore(kept) => {
            if occupied(turn, live) {
                splice(state, turn.dest, Cut::Remove)
            } else {
                put(
                    state,
                    turn.dest,
                    live,
                    Fill::Node {
                        object: kept.object,
                        perm: kept.perm,
                    },
                )
            }
        }
    }
}

fn observed(state: Converge, turn: &Turn, event: Event) -> (Converge, Command) {
    match event {
        Event::Observed { live, temporary } => match temporary {
            Some(stale) => examine(state, turn, &stale, Then::Again),
            None => act(state, turn, &live),
        },
        Event::Created
        | Event::Exists
        | Event::Exchanged(_)
        | Event::Withdrawn(_)
        | Event::Missing
        | Event::Spliced { .. }
        | Event::Reverted { .. }
        | Event::Stored
        | Event::Synced
        | Event::Done
        | Event::Failed => halt(state, End::Refused),
    }
}

fn recorded(state: Converge, turn: &Turn, event: Event) -> (Converge, Command) {
    match event {
        Event::Stored => (
            Converge {
                recorded: true,
                phase: Phase::Observing,
                ..state
            },
            Command::Observe(turn.dest),
        ),
        Event::Observed { .. }
        | Event::Created
        | Event::Exists
        | Event::Exchanged(_)
        | Event::Withdrawn(_)
        | Event::Missing
        | Event::Spliced { .. }
        | Event::Reverted { .. }
        | Event::Synced
        | Event::Done
        | Event::Failed => halt(state, End::Refused),
    }
}

fn created(state: Converge, turn: &Turn, event: Event) -> (Converge, Command) {
    match event {
        Event::Created => leave(state, turn),
        Event::Exists => again(state, turn),
        Event::Observed { .. }
        | Event::Exchanged(_)
        | Event::Withdrawn(_)
        | Event::Missing
        | Event::Spliced { .. }
        | Event::Reverted { .. }
        | Event::Stored
        | Event::Synced
        | Event::Done
        | Event::Failed => halt(state, End::Refused),
    }
}

fn took(state: Converge, turn: &Turn, event: Event) -> (Converge, Command) {
    match event {
        Event::Exchanged(out) | Event::Withdrawn(out) => examine(state, turn, &out, Then::Next),
        Event::Missing => again(state, turn),
        Event::Observed { .. }
        | Event::Created
        | Event::Exists
        | Event::Spliced { .. }
        | Event::Reverted { .. }
        | Event::Stored
        | Event::Synced
        | Event::Done
        | Event::Failed => halt(state, End::Refused),
    }
}

/// claim: DEP-21
/// A splice exchanged. What came out is discarded only when it is what the
/// splice read, by its bytes and all twelve bits; otherwise the file was
/// written meanwhile and goes back (D-0048).
fn spliced(state: Converge, turn: &Turn, event: Event) -> (Converge, Command) {
    match event {
        Event::Created => leave(state, turn),
        Event::Exists | Event::Missing => again(state, turn),
        Event::Spliced { read, wrote, out } => {
            if exactly(&read, &out) {
                (
                    set(state, Phase::Discarding(Then::Again)),
                    Command::Discard(turn.dest),
                )
            } else {
                (
                    set(state, Phase::Reverting(wrote)),
                    Command::Revert(turn.dest),
                )
            }
        }
        Event::Observed { .. }
        | Event::Exchanged(_)
        | Event::Withdrawn(_)
        | Event::Reverted { .. }
        | Event::Stored
        | Event::Synced
        | Event::Done
        | Event::Failed => halt(state, End::Refused),
    }
}

/// claim: DEP-21
/// The exchange back returned. Discarded only when it is the very file the
/// splice wrote, by identity, and unchanged; anything else is kept.
fn reverted(state: Converge, turn: &Turn, wrote: &Kept, event: Event) -> (Converge, Command) {
    match event {
        Event::Reverted { out, ours } => {
            if ours && exactly(wrote, &out) {
                (
                    set(state, Phase::Discarding(Then::Again)),
                    Command::Discard(turn.dest),
                )
            } else {
                (
                    set(state, Phase::Keeping(Then::Again)),
                    Command::Keep(turn.dest),
                )
            }
        }
        Event::Missing => (
            set(state, Phase::Keeping(Then::Again)),
            Command::Keep(turn.dest),
        ),
        Event::Observed { .. }
        | Event::Created
        | Event::Exists
        | Event::Exchanged(_)
        | Event::Withdrawn(_)
        | Event::Spliced { .. }
        | Event::Stored
        | Event::Synced
        | Event::Done
        | Event::Failed => halt(state, End::Refused),
    }
}

/// `Discard` or `Report` is done.
fn acknowledged(state: Converge, turn: &Turn, then: Then, event: Event) -> (Converge, Command) {
    match event {
        Event::Done => follow(state, turn, then),
        Event::Observed { .. }
        | Event::Created
        | Event::Exists
        | Event::Exchanged(_)
        | Event::Withdrawn(_)
        | Event::Missing
        | Event::Spliced { .. }
        | Event::Reverted { .. }
        | Event::Stored
        | Event::Synced
        | Event::Failed => halt(state, End::Refused),
    }
}

fn kept(state: Converge, turn: &Turn, then: Then, event: Event) -> (Converge, Command) {
    match event {
        Event::Stored => report(state, turn.dest, Note::Displaced, then),
        Event::Observed { .. }
        | Event::Created
        | Event::Exists
        | Event::Exchanged(_)
        | Event::Withdrawn(_)
        | Event::Missing
        | Event::Spliced { .. }
        | Event::Reverted { .. }
        | Event::Synced
        | Event::Done
        | Event::Failed => halt(state, End::Refused),
    }
}

/// The last command was carried out and returns nothing.
fn done(event: &Event) -> bool {
    match event {
        Event::Done => true,
        Event::Observed { .. }
        | Event::Created
        | Event::Exists
        | Event::Exchanged(_)
        | Event::Withdrawn(_)
        | Event::Missing
        | Event::Spliced { .. }
        | Event::Reverted { .. }
        | Event::Stored
        | Event::Synced
        | Event::Failed => false,
    }
}

/// The directories and the state directory are synced.
fn synced(event: &Event) -> bool {
    match event {
        Event::Synced => true,
        Event::Observed { .. }
        | Event::Created
        | Event::Exists
        | Event::Exchanged(_)
        | Event::Withdrawn(_)
        | Event::Missing
        | Event::Spliced { .. }
        | Event::Reverted { .. }
        | Event::Stored
        | Event::Done
        | Event::Failed => false,
    }
}

/// claim: DEP-7
/// The end of the list: `Sync`, then `ForgetHooks` when the converge started
/// from no generation, `Announce`, `ClearPending`, `Halt`, each in answer to
/// the one before.
fn finish(state: Converge, event: Event) -> (Converge, Command) {
    let done = done(&event);
    let synced = synced(&event);
    match &state.phase {
        Phase::Syncing => {
            if !synced {
                halt(state, End::Refused)
            } else if state.forget {
                (set(state, Phase::Forgetting), Command::ForgetHooks)
            } else {
                (set(state, Phase::Announcing), Command::Announce)
            }
        }
        Phase::Forgetting => {
            if done {
                (set(state, Phase::Announcing), Command::Announce)
            } else {
                halt(state, End::Refused)
            }
        }
        Phase::Announcing => {
            if done {
                (set(state, Phase::Clearing), Command::ClearPending)
            } else {
                halt(state, End::Refused)
            }
        }
        Phase::Clearing => {
            if done {
                halt(state, End::Settled)
            } else {
                halt(state, End::Refused)
            }
        }
        Phase::Observing
        | Phase::Recording
        | Phase::Creating
        | Phase::Taking
        | Phase::Splicing
        | Phase::Reverting(_)
        | Phase::Discarding(_)
        | Phase::Keeping(_)
        | Phase::Reporting(_)
        | Phase::Halted(_) => halt(state, End::Refused),
    }
}

/// One destination's turn: the answer to the command that is out.
fn visit(state: Converge, turn: &Turn, event: Event) -> (Converge, Command) {
    match &state.phase {
        Phase::Observing => observed(state, turn, event),
        Phase::Recording => recorded(state, turn, event),
        Phase::Creating => created(state, turn, event),
        Phase::Taking => took(state, turn, event),
        Phase::Splicing => spliced(state, turn, event),
        Phase::Reverting(wrote) => {
            let wrote = *wrote;
            reverted(state, turn, &wrote, event)
        }
        Phase::Discarding(then) => {
            let then = *then;
            acknowledged(state, turn, then, event)
        }
        Phase::Keeping(then) => {
            let then = *then;
            kept(state, turn, then, event)
        }
        Phase::Reporting(then) => {
            let then = *then;
            acknowledged(state, turn, then, event)
        }
        Phase::Syncing
        | Phase::Forgetting
        | Phase::Announcing
        | Phase::Clearing
        | Phase::Halted(_) => finish(state, event),
    }
}

/// How the machine ended, once it has.
fn ended(state: &Converge) -> Option<End> {
    match &state.phase {
        Phase::Halted(end) => Some(*end),
        Phase::Observing
        | Phase::Recording
        | Phase::Creating
        | Phase::Taking
        | Phase::Splicing
        | Phase::Reverting(_)
        | Phase::Discarding(_)
        | Phase::Keeping(_)
        | Phase::Reporting(_)
        | Phase::Syncing
        | Phase::Forgetting
        | Phase::Announcing
        | Phase::Clearing => None,
    }
}

/// The effect of the last command failed.
fn failed(event: &Event) -> bool {
    match event {
        Event::Failed => true,
        Event::Observed { .. }
        | Event::Created
        | Event::Exists
        | Event::Exchanged(_)
        | Event::Withdrawn(_)
        | Event::Missing
        | Event::Spliced { .. }
        | Event::Reverted { .. }
        | Event::Stored
        | Event::Synced
        | Event::Done => false,
    }
}

/// The next command, given the result of the last. A halted machine stays
/// halted; a failed effect halts with `pending` in place; an event the state
/// does not expect halts as a refusal.
pub fn step(state: Converge, event: Event) -> (Converge, Command) {
    if let Some(end) = ended(&state) {
        return halt(state, end);
    }
    if failed(&event) {
        return halt(state, End::Failed);
    }
    if state.next < state.work.len() {
        let turn = state.work[state.next];
        visit(state, &turn, event)
    } else {
        finish(state, event)
    }
}
