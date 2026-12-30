//! Spec: docs/spec/architecture.md
//!
//! Ring 2: ports for every effect, in-memory fakes of them, and the drivers that
//! interpret kernel commands over the ports. The engine never names an adapter.
pub mod author;
pub mod deploy;
pub mod env;
pub mod fetch;
pub mod fs_exec;
pub mod gc;
pub mod lock;
pub mod port;
pub mod progress;
pub mod session;
pub mod state;
pub mod store;
pub mod update;
pub mod workspace;
