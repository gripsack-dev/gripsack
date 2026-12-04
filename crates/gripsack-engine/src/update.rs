//! Spec: docs/spec/cli.md
//!
//! `grip self-update` replaces the running binary. The carried implementation is still
//! `crates/gripsack/src/commands/self_update`; it moves here behind the `Fs`, `Net` and `Clock` ports.
