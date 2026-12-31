//! Spec: docs/spec/architecture.md
//!
//! Conveniences of blocks, the converge machine, filesystem plans and repair.

use crate::block::{Block, ScanFailure, SpliceRefusal};
use crate::converge::{Command, Fill, Phase};
use crate::deploy::{Action, Entry, Kept, Live, Settle};
use crate::fs_plan::{Op, WellFormedError};
use crate::repair::{ExchangeRefusal, RepairDisposition, RepairFacts};
use core::fmt;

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
            .field("origin", &self.origin)
            .field("takeover", &self.takeover)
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
