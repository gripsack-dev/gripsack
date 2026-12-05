//! Spec: docs/spec/store.md
//!
//! The filesystem adapter: [`RealFs`], `Fs` over the `*at` syscalls, and
//! the fault boundary every one of its effects passes (`fault`).

pub mod fault;
pub mod real;
pub use real::{RealDir, RealFile, RealFs};
