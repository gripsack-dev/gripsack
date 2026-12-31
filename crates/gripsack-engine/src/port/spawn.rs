//! Spec: docs/spec/architecture.md
//!
//! `Spawn`: start a program. `run` waits for it, bounded, and returns what it
//! printed; `exec` replaces this process with it and returns only when that
//! failed. For `run` a [`Launch`] is the whole description: the program
//! inherits no environment and no working directory from `grip`. `exec` is
//! `grip run` and `grip shell`: the program is the caller's own command, so
//! it keeps the caller's environment with the launch's variables laid over
//! it. The engine never sees that environment (`NET-3`).

use super::errno::Errno;
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    /// An absolute path, or one name looked up in this launch's own `PATH`.
    pub program: OsString,
    /// The arguments after the program's name.
    pub args: Vec<OsString>,
    /// For `run`, the whole environment: nothing is inherited. For `exec`,
    /// what is set over the environment of this process; a later entry of
    /// one name wins.
    pub env: Vec<(OsString, OsString)>,
    /// For `exec`, what is taken out of the environment of this process.
    /// `run` inherits nothing, so there it says nothing.
    pub unset: Vec<OsString>,
    /// The directory the program starts in. Absolute, or the launch is
    /// refused with `InvalidInput`.
    pub dir: PathBuf,
    /// Bytes for standard input, which is then closed. `exec` ignores it:
    /// the new program keeps this process's standard streams.
    pub input: Vec<u8>,
}

/// How a program that `run` waited for ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// The exit code; `None` when a signal ended it.
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    /// The end of standard error, for a diagnostic.
    pub stderr: Vec<u8>,
}

impl Status {
    /// An exit with `code` that printed nothing.
    pub fn exited(code: i32) -> Self {
        Self {
            code: Some(code),
            stdout: Vec::new(),
            stderr: Vec::new(),
        }
    }

    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

pub trait Spawn {
    /// Start the program, feed it `input`, wait, and return its status. A
    /// program that cannot be started is an error (`NotFound` when it does
    /// not exist), and so is one stopped for exceeding the adapter's time or
    /// output bounds (`TimedOut`, `FileTooLarge`).
    fn run(&self, launch: &Launch) -> io::Result<Status>;

    /// Replace this process with the program, which keeps the standard
    /// streams and the environment of this process, with `launch.env` set
    /// over it, and every lock given to `Locks::pass_on`. Returns only the
    /// reason it could not.
    fn exec(&self, launch: &Launch) -> io::Result<Infallible>;
}

type Program = Box<dyn Fn(&Launch) -> Status + Send + Sync>;

#[derive(Debug, Default)]
struct State {
    launches: Vec<Launch>,
    /// Fail the launch with this index once, before it starts.
    fail_at: Option<(usize, Errno)>,
}

/// The marker inside the error a successful fake `exec` returns: the fake
/// cannot stop existing.
#[derive(Debug)]
struct Replaced;

impl fmt::Display for Replaced {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("exec: the process was replaced")
    }
}

impl std::error::Error for Replaced {}

/// An in-memory [`Spawn`]: a table of programs, each a function from the
/// launch to its status, a record of every launch, and one injected failure.
/// A program that is not in the table does not exist.
#[derive(Default)]
pub struct MemSpawn {
    programs: BTreeMap<OsString, Program>,
    state: Mutex<State>,
}

impl fmt::Debug for MemSpawn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemSpawn")
            .field("programs", &self.programs.keys().collect::<Vec<_>>())
            .field("launches", &self.lock().launches.len())
            .finish()
    }
}

impl MemSpawn {
    pub fn new() -> Self {
        Self::default()
    }

    /// Install `behaviour` as the program `name`. It may act on other fakes
    /// it captured, as the real program acts on the filesystem.
    pub fn program(
        mut self,
        name: impl Into<OsString>,
        behaviour: impl Fn(&Launch) -> Status + Send + Sync + 'static,
    ) -> Self {
        self.programs.insert(name.into(), Box::new(behaviour));
        self
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Fail launch number `index` (counted from zero over `run` and `exec`)
    /// once with `errno`, without starting the program.
    pub fn fail_at(&self, index: usize, errno: Errno) {
        self.lock().fail_at = Some((index, errno));
    }

    /// Every launch so far, in order, failed ones included.
    pub fn launches(&self) -> Vec<Launch> {
        self.lock().launches.clone()
    }

    /// Whether `error` is the fake's "`exec` succeeded".
    pub fn is_exec(error: &io::Error) -> bool {
        error.get_ref().is_some_and(|inner| inner.is::<Replaced>())
    }

    fn admit(&self, launch: &Launch) -> io::Result<&Program> {
        let mut state = self.lock();
        let index = state.launches.len();
        state.launches.push(launch.clone());
        if let Some((at, errno)) = state.fail_at
            && at == index
        {
            state.fail_at = None;
            return Err(errno.into());
        }
        if !launch.dir.is_absolute() {
            return Err(Errno::INVAL.into());
        }
        self.programs
            .get(&launch.program)
            .ok_or_else(|| Errno::NOENT.into())
    }
}

impl Spawn for MemSpawn {
    fn run(&self, launch: &Launch) -> io::Result<Status> {
        let program = self.admit(launch)?;
        Ok(program(launch))
    }

    fn exec(&self, launch: &Launch) -> io::Result<Infallible> {
        self.admit(launch)?;
        Err(io::Error::other(Replaced))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch(program: &str) -> Launch {
        Launch {
            program: program.into(),
            args: Vec::new(),
            env: Vec::new(),
            unset: Vec::new(),
            dir: "/".into(),
            input: Vec::new(),
        }
    }

    #[test]
    fn an_injected_failure_starts_nothing_and_is_recorded() {
        let spawn = MemSpawn::new().program("tool", |_| Status::exited(0));
        spawn.fail_at(1, Errno::IO);
        assert!(spawn.run(&launch("tool")).unwrap().success());
        let error = spawn.run(&launch("tool")).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(Errno::IO.raw_os_error()));
        assert!(spawn.run(&launch("tool")).unwrap().success());
        assert_eq!(spawn.launches().len(), 3);
    }

    #[test]
    fn a_fake_exec_of_a_known_program_is_told_apart_from_a_failure() {
        let spawn = MemSpawn::new().program("shell", |_| Status::exited(0));
        let replaced = spawn.exec(&launch("shell")).unwrap_err();
        assert!(MemSpawn::is_exec(&replaced));
        let missing = spawn.exec(&launch("absent")).unwrap_err();
        assert!(!MemSpawn::is_exec(&missing));
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
    }
}
