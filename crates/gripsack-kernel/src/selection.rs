//! Spec: docs/spec/deploy.md
//!
//! Exact lifecycle selection identity: a transaction identity and the
//! selection (generation plus transaction) a flip binds. Compares only
//! admitted values and never touches the filesystem. The commit classifier
//! of 0.63 is not carried; `fresh` (K6) and byte-exact `same` are.
use crate::GenerationId;

pub const TRANSACTION_ID_BYTES: usize = 32;

pub struct TransactionId {
    bytes: [u8; TRANSACTION_ID_BYTES],
}

impl TransactionId {
    pub fn from_bytes(bytes: [u8; TRANSACTION_ID_BYTES]) -> Self {
        Self { bytes }
    }

    pub fn as_bytes(&self) -> &[u8; TRANSACTION_ID_BYTES] {
        &self.bytes
    }

    /// Byte-exact identity, as a kernel loop the proofs can reason about.
    pub fn same(&self, other: &TransactionId) -> bool {
        let mut i = 0;
        while i < TRANSACTION_ID_BYTES {
            if self.bytes[i] != other.bytes[i] {
                return false;
            }
            i += 1;
        }
        true
    }
}

/// Historical pointers remain generation-scoped. New pointers bind a unique
/// transaction even when rollback reactivates the already-current generation.
pub enum SelectionIdentity {
    Legacy {
        generation: GenerationId,
    },
    Transaction {
        generation: GenerationId,
        transaction: TransactionId,
    },
}

impl SelectionIdentity {
    pub fn legacy(generation: GenerationId) -> Self {
        Self::Legacy { generation }
    }

    pub fn transaction(generation: GenerationId, transaction: TransactionId) -> Self {
        Self::Transaction {
            generation,
            transaction,
        }
    }

    pub fn generation(&self) -> GenerationId {
        match self {
            Self::Legacy { generation } => *generation,
            Self::Transaction { generation, .. } => *generation,
        }
    }

    pub fn transaction_id(&self) -> Option<&TransactionId> {
        match self {
            Self::Legacy { .. } => None,
            Self::Transaction { transaction, .. } => Some(transaction),
        }
    }

    /// Exact identity: same shape, same generation and (for transactions)
    /// the same transaction bytes. A legacy pointer never equals a
    /// transaction pointer of the same generation.
    pub fn same(&self, other: &SelectionIdentity) -> bool {
        match (self, other) {
            (Self::Legacy { generation: a }, Self::Legacy { generation: b }) => a.same(*b),
            (
                Self::Transaction {
                    generation: a,
                    transaction: ta,
                },
                Self::Transaction {
                    generation: b,
                    transaction: tb,
                },
            ) => a.same(*b) && ta.same(tb),
            _ => false,
        }
    }
}

/// A flip binds a new transaction (K6): never a legacy pointer, never the
/// transaction of the selection it replaces. Apply's publication and
/// rollback's reselection both ask this before their flip.
pub fn fresh(reselect: &SelectionIdentity, previous: &Option<SelectionIdentity>) -> bool {
    match reselect {
        SelectionIdentity::Legacy { .. } => false,
        SelectionIdentity::Transaction { transaction, .. } => match previous {
            None => true,
            Some(SelectionIdentity::Legacy { .. }) => true,
            Some(SelectionIdentity::Transaction {
                transaction: replaced,
                ..
            }) => !transaction.same(replaced),
        },
    }
}
