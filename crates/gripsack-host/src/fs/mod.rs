//! Spec: docs/spec/store.md
//!
//! The filesystem adapter: [`RealFs`], `Fs` over the `*at` syscalls.

pub mod real;
pub use real::{RealDir, RealFile, RealFs};
