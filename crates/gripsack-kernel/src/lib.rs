//! Spec: docs/spec/architecture.md
//!
//! gripsack ring-0 kernel: pure decisions over typed state.
//!
//! Everything here is plain safe Rust shaped for the Charon/Aeneas
//! translation: no IO, no floats, no `dyn`, no dependencies, `no_std`
//! plus `alloc`. The `proofs` gate translates this crate to Lean 4
//! (`proofs/Extracted/`, committed) and proves the kernel theorems over
//! that translation (`proofs/Kernel/`). Proofs are about the shipped code:
//! there is no hand-written Lean copy of these functions.
//!
//! Crate rules: effects stay in the caller's crate; rendering stays out;
//! equality that a theorem depends on is written as an explicit kernel
//! function (`same`) rather than a derived trait, so the proved call graph
//! reaches only the Aeneas standard-library models and no axiomatized
//! external.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

// Carried from 0.63 with their proofs: block splice (K5), numbering (K6),
// retention (K4).
pub mod block;
pub mod convenience;
pub mod generation;
pub mod ids;
pub mod publication;
pub mod release;
pub mod retention;

// New in 1.0; each lands with its theorems (docs/spec).
pub mod admission;
pub mod adopt;
pub mod capture;
pub mod converge;
pub mod cooldown;
pub mod crossing;
pub mod deploy;
pub mod discover;
pub mod env_admit;
pub mod env_expr;
pub mod fs_plan;
pub mod glob;
pub mod inputs;
pub mod layer_dag;
pub mod lock;
pub mod mirror;
pub mod overlay;
pub mod patch;
pub mod prefix;
pub mod repair;
pub mod script_notice;
pub mod select;
pub mod tree;
pub mod version;
pub mod view;

pub use generation::{GenerationId, GenerationList};
pub use ids::{CmdId, DestId, Digest, GenId};
