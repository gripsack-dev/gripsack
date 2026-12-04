//! Spec: docs/spec/deploy.md
//!
//! Stage, commit and converge: drivers over `kernel::deploy` and `kernel::converge`. Lands with #480 and #504.
pub mod commit;
pub mod hooks;
pub mod interpret;
pub mod observe;
pub mod stage;
