//! Spec: docs/spec/cli.md
//!
//! Ring 4, core tier: the `grip` command line without authority. Argument types
//! (`cli`), exit statuses (`exit`), the sink a command writes to (`output`),
//! colour and diagnostics as text and JSON (`render`) and the command
//! implementations (`commands`). Every effect reaches a command through a port
//! trait passed as a parameter; this crate never names an adapter and does no
//! I/O. The `gripsack` binary builds the adapters and wires them in.

pub mod cli;
pub mod commands;
pub mod exit;
pub mod output;
pub mod render;
