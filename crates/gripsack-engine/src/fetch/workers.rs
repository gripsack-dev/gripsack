//! Spec: docs/spec/store.md
//!
//! The scoped transfer workers shared by lock and environment preparation.
//! Callers keep at most one window of handles, and join in input order.

use std::io;
use std::thread::{Builder, Scope, ScopedJoinHandle};

pub(crate) const WINDOW: usize = 4;

pub(crate) fn start<'s, 'env: 's, T: Send + 's>(
    scope: &'s Scope<'s, 'env>,
    work: impl FnOnce() -> T + Send + 's,
) -> io::Result<ScopedJoinHandle<'s, T>> {
    Builder::new().spawn_scoped(scope, work)
}
