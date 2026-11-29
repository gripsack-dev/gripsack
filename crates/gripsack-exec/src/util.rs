//! Small shared helpers.

use std::io;
use std::path::{Path, PathBuf};

/// An exclusive flock on `$GRIPSACK_HOME/locks/<name>.flock` — held
/// for one step's duration (0007 §4), dropped on scope exit. Two
/// concurrent `grip` runs serialize on the same file. The primitive
/// lives in gripsack-host (fs::FlockGuard) — one implementation for
/// apply, trust, and tool provisioning.
pub use gripsack_host::fs::FlockGuard;

/// One serialized mutation lifecycle (0045 F4): owns the
/// `$GRIPSACK_HOME/locks/apply.flock` guard AND the home it locks.
/// Public mutation APIs (`gc`, `rollback_generation`,
/// `verify_store`) take `&LifecycleSession` instead of a bare home,
/// so the lock can no longer be a caller convention — and a session
/// for home A can never authorize a mutation in home B. `apply` and
/// `update` acquire a session internally (their public shape is
/// unchanged). There is deliberately no "assume locked" constructor.
pub struct LifecycleSession {
    _guard: FlockGuard,
    home: PathBuf,
}

/// Who this process is when it holds the lifecycle lock, and how it
/// announces a wait (#422). Set once by the CLI for user-facing commands;
/// unset (managed launchers, library tests) means: wait silently, record
/// only the pid.
struct LockIdentity {
    command: String,
    on_wait: fn(Option<&str>),
}
static LOCK_IDENTITY: std::sync::OnceLock<LockIdentity> = std::sync::OnceLock::new();

/// Name this process in the lifecycle lock's holder record and announce
/// waits for it. `on_wait` receives the current holder's description
/// (`pid 123: grip update`) when one is readable. The library never prints.
pub fn announce_lifecycle_waits(command: impl Into<String>, on_wait: fn(Option<&str>)) {
    let _ = LOCK_IDENTITY.set(LockIdentity {
        command: command.into(),
        on_wait,
    });
}

const LOCK_DIRECTORY: &str = "locks";
const LIFECYCLE_LOCK: &str = "apply";
/// The holder record is advisory text, never used for a decision.
const MAX_HOLDER_BYTES: u64 = 256;

/// The live holder's self-description, if its record names a running pid.
fn lifecycle_holder(lock: &Path) -> Option<String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(lock)
        .ok()?
        .take(MAX_HOLDER_BYTES)
        .read_to_string(&mut text)
        .ok()?;
    let text = text.trim();
    let pid: libc::pid_t = text
        .strip_prefix("pid ")?
        .split(':')
        .next()?
        .trim()
        .parse()
        .ok()?;
    // SAFETY: signal 0 only probes existence; a stale record names no one.
    (pid > 0 && unsafe { libc::kill(pid, 0) } == 0).then(|| text.to_owned())
}

impl LifecycleSession {
    /// Take the lifecycle lock for `home`; blocks while another
    /// gripsack process holds it. A blocked caller is announced first
    /// through [`announce_lifecycle_waits`], and the holder records its
    /// pid and command in the lock file for the next waiter.
    pub fn acquire(home: &Path) -> io::Result<Self> {
        let directory = home.join(LOCK_DIRECTORY);
        let guard = match gripsack_host::fs::FlockGuard::try_acquire(&directory, LIFECYCLE_LOCK)? {
            Some(guard) => guard,
            None => {
                if let Some(identity) = LOCK_IDENTITY.get() {
                    let lock = directory.join(format!("{LIFECYCLE_LOCK}.flock"));
                    (identity.on_wait)(lifecycle_holder(&lock).as_deref());
                }
                gripsack_host::fs::FlockGuard::acquire(&directory, LIFECYCLE_LOCK)?
            }
        };
        let command = LOCK_IDENTITY
            .get()
            .map_or("grip", |identity| identity.command.as_str());
        // Best effort: an unwritable record only loses the "held by" text.
        let _ = guard.record(format!("pid {}: {command}\n", std::process::id()).as_bytes());
        Ok(Self {
            _guard: guard,
            home: home.to_path_buf(),
        })
    }

    /// The home THIS session's lock serializes — the only home its
    /// mutation authority covers.
    pub fn home(&self) -> &Path {
        &self.home
    }
}

/// Test-only kill switch (plan/0025 acceptance):
/// GRIPSACK_CRASH_AFTER=<phase> aborts the process right after the
/// named phase, so e2e can exercise the crash windows the journal
/// closes. abort() skips destructors like a kill -9; the OS releases
/// the flocks. Never set outside tests.
pub fn crash_hook(phase: &str) {
    if std::env::var("GRIPSACK_CRASH_AFTER").as_deref() == Ok(phase) {
        std::process::abort();
    }
}
