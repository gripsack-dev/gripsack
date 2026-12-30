//! Spec: docs/spec/architecture.md
//!
//! Conveniences of hook inputs.

use crate::inputs::{
    AtomDiff, AtomDigest, DiffOp, DueReason, HookDisposition, HookRecord, InputKind,
};
use core::{cmp::Ordering, fmt};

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
