//! The kernel of the planted workspace: one enum of its own.
#![no_std]

/// Two kinds, as the real kernel has many.
#[derive(Clone, Copy)]
pub enum Kind {
    /// The first.
    First,
    /// The second.
    Second,
}
