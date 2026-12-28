//! The kernel of the planted workspace: one enum of its own.
#![no_std]

/// Two kinds, as the real kernel has many.
#[repr(u8)]
#[derive(Clone, Copy)]
pub enum Kind {
    /// The first.
    First = 1,
    /// The second.
    Second = 2,
}
