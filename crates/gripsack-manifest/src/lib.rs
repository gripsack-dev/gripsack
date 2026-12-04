//! Spec: docs/spec/manifest.md
//!
//! Ring 1: the `gripsack.toml` reader and typed model, the `gripsack.lock` codec, `resolve`,
//! the home plan, and diagnostics as data. No capability parameters exist here, so reading
//! and resolving a file cannot touch the world.
#![forbid(unsafe_code)]

pub mod diag;
pub mod home;
pub mod lock;
pub mod lower;
pub mod model;
pub mod names;
pub mod resolve;
pub mod spec;
pub mod syntax;
