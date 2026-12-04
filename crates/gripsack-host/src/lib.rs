//! Spec: docs/spec/architecture.md
//!
//! Ring 3: the real adapters for the engine's ports.
//!
//! - [`budget`]: the elapsed-time budget shared by `net` and `proc`;
//! - [`clock`]: the monotonic clock behind `Clock`;
//! - [`fs`]: the cap-std filesystem and the `*at` syscall `Fs` (`RealFs`);
//! - [`host`]: the `Host` snapshot of this machine;
//! - [`locks`]: `flock` on files under `$GRIPSACK_HOME/locks/`;
//! - [`net`]: bounded HTTPS over rustls;
//! - [`proc`]: bounded process spawn, and the Conda helper process.

pub mod budget;
pub mod clock;
pub mod fs;
pub mod host;
pub mod locks;
pub mod net;
pub mod proc;
