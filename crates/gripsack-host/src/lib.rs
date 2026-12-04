//! Spec: docs/spec/architecture.md
//!
//! Ring 3: the real adapters for the engine's ports.
//!
//! - [`budget`]: the elapsed-time budget shared by `net` and `proc`;
//! - [`fs`]: the cap-std filesystem and the `*at` syscall `Storage` (`RealFs`);
//! - [`net`]: bounded HTTPS over rustls;
//! - [`proc`]: bounded process spawn, and the Conda helper process;
//! - `locks`: `flock` on files under `$GRIPSACK_HOME/locks/`.

pub mod budget;
pub mod fs;
pub mod locks;
pub mod net;
pub mod proc;
