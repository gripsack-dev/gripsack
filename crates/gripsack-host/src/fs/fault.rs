//! Spec: docs/spec/store.md
//!
//! Debug/test-only observation and fault injection at real filesystem calls.
//! Release builds inline directly to the operation; no environment lookups.

use std::{io, path::Path};

pub use gripsack_engine::port::Boundary;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Before,
    After,
}

#[inline]
pub fn operation<T>(
    boundary: Boundary,
    path: &Path,
    perform: impl FnOnce() -> io::Result<T>,
) -> io::Result<T> {
    checkpoint(boundary, Edge::Before, path)?;
    let result = perform()?;
    checkpoint(boundary, Edge::After, path)?;
    Ok(result)
}

#[cfg(not(any(debug_assertions, test)))]
#[inline(always)]
fn checkpoint(_: Boundary, _: Edge, _: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(any(debug_assertions, test))]
fn checkpoint(boundary: Boundary, edge: Edge, path: &Path) -> io::Result<()> {
    use std::io::Write;
    use std::sync::{LazyLock, Mutex};
    struct Config {
        trace: Option<std::path::PathBuf>,
        cut: Option<usize>,
        kill: bool,
        reads: bool,
        errno: Option<i32>,
        ordinal: usize,
    }
    static CONFIG: LazyLock<Mutex<Config>> = LazyLock::new(|| {
        Mutex::new(Config {
            trace: std::env::var_os("GRIPSACK_FS_TRACE").map(Into::into),
            cut: std::env::var("GRIPSACK_FS_CUT")
                .ok()
                .and_then(|s| s.parse().ok()),
            kill: std::env::var("GRIPSACK_FS_FAULT").as_deref() == Ok("kill"),
            ordinal: 0,
            reads: std::env::var("GRIPSACK_FS_INCLUDE_READS").as_deref() == Ok("1"),
            errno: match std::env::var("GRIPSACK_FS_FAULT").as_deref() {
                Ok("eio") => Some(libc::EIO),
                Ok("permission") => Some(libc::EACCES),
                _ => None,
            },
        })
    });
    let mut state = CONFIG.lock().expect("fault observer");
    if matches!(boundary, Boundary::Read) && !state.reads {
        return Ok(());
    }
    if state.trace.is_none() && state.cut.is_none() {
        return Ok(());
    }
    state.ordinal += 1;
    if let Some(trace) = &state.trace {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(trace)?;
        // Debug path formatting escapes newlines/tabs: each event is one row.
        writeln!(file, "{}\t{edge:?}\t{boundary:?}\t{path:?}", state.ordinal)?;
    }
    if state.cut == Some(state.ordinal) {
        if state.kill {
            // Abrupt process loss without invoking host core-dump handlers.
            // Only this process is targeted; no cleanup/destructors run.
            rustix::process::kill_process(
                rustix::process::getpid(),
                rustix::process::Signal::KILL,
            )?;
        }
        if let Some(errno) = state.errno {
            return Err(io::Error::from_raw_os_error(errno));
        }
        return Err(io::Error::other(format!("injected {edge:?} {boundary:?}")));
    }
    Ok(())
}
