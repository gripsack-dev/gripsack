//! Spec: docs/spec/env.md
//!
//! The launch: what `launch_plan` sets (`ENV-3`, `ENV-10`), and the protocol
//! of `run` as `models/Launch.tla` has it: the store lock, shared; prepare;
//! the root and its lock; the store lock released; `exec`.

mod support;

use gripsack_engine::env::launch::{FALLBACK_SHELL, GRIP_ENV, GRIPSACK_ROOT, GRIPSACK_SHELL};
use gripsack_engine::env::{
    self, Command, EnvError, Place, Prepared, STORE_LOCK, launch_plan, prepare,
};
use gripsack_engine::port::{
    Errno, Host, Launch, Locks, MemFs, MemGuard, MemLocks, MemSpawn, Name,
};
use std::cell::RefCell;
use std::ffi::OsString;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::rc::Rc;
use support::env::{STATE, World, resolved};
use support::name;

fn project() -> Place<'static> {
    Place {
        workspace: Path::new("/work/api"),
        project: true,
        dir: Path::new("/work/api/src"),
    }
}

fn home() -> Place<'static> {
    Place {
        workspace: Path::new("/home/u/dotfiles"),
        project: false,
        dir: Path::new("/tmp"),
    }
}

fn host(variables: &[(&str, &str)]) -> Host {
    Host::new(
        variables
            .iter()
            .map(|(name, value)| (name.into(), value.into())),
        Some((2, 39)),
        [],
    )
}

fn caller() -> Host {
    host(&[
        ("HOME", "/home/u"),
        ("SHELL", "/bin/zsh"),
        ("PATH", "/usr/local/bin:/usr/bin"),
    ])
}

fn tool(args: &[&str]) -> Command {
    Command::Run {
        program: "tool".into(),
        args: args.iter().map(OsString::from).collect(),
    }
}

fn prepared(world: &World, env: Option<&str>) -> Prepared {
    prepare(&resolved(env), &world.sync_caps()).unwrap()
}

fn variables(launch: &Launch) -> Vec<(&str, &str)> {
    launch
        .env
        .iter()
        .map(|(name, value)| (name.to_str().unwrap(), value.to_str().unwrap()))
        .collect()
}

/// The value the program sees: the last entry of the name.
fn seen<'a>(launch: &'a Launch, name: &str) -> Option<&'a str> {
    variables(launch)
        .into_iter()
        .rev()
        .find(|(found, _)| *found == name)
        .map(|(_, value)| value)
}

// claim: ENV-3
#[test]
fn environment_is_exact() {
    let world = World::new();
    let cpp = prepared(&world, Some("cpp"));
    let bin = format!("{STATE}/envs/{}/bin", cpp.digest);
    let plan = launch_plan(&cpp, tool(&["--version"]), &project(), &caller());
    assert_eq!(plan.program, "tool");
    assert_eq!(plan.args, ["--version"]);
    assert_eq!(plan.dir, Path::new("/work/api/src"));
    assert!(plan.input.is_empty());
    // The variables of the file, the later layer's value for each, then
    // `PATH` and the three names of the environment, and nothing else. The
    // caller's own variables are not here: `exec` keeps them.
    assert_eq!(
        variables(&plan),
        [
            ("CACHE", "/home/u/.cache/tools"),
            ("CC", "gcc"),
            ("EDITOR", "hx"),
            ("PATH", format!("{bin}:/usr/local/bin:/usr/bin").as_str()),
            (GRIP_ENV, "cpp"),
            (GRIPSACK_SHELL, "api:cpp"),
            (GRIPSACK_ROOT, "/work/api"),
        ]
    );

    // The default environment has neither `CC` nor `gcc`.
    let default = prepared(&world, None);
    let plan = launch_plan(&default, Command::Shell, &project(), &caller());
    assert_eq!(plan.program, "/bin/zsh");
    assert!(plan.args.is_empty());
    let default_bin = format!("{STATE}/envs/{}/bin", default.digest);
    assert_eq!(
        variables(&plan),
        [
            ("CACHE", "/home/u/.cache/tools"),
            ("EDITOR", "nvim"),
            (
                "PATH",
                format!("{default_bin}:/usr/local/bin:/usr/bin").as_str()
            ),
            (GRIP_ENV, "default"),
            (GRIPSACK_SHELL, "api"),
            (GRIPSACK_ROOT, "/work/api"),
        ]
    );

    // A caller without `PATH`, `SHELL` or `HOME`: the commands alone, the
    // shell every system has, and the value as it was written.
    let plan = launch_plan(&default, Command::Shell, &project(), &host(&[("PATH", "")]));
    assert_eq!(plan.program, FALLBACK_SHELL);
    assert_eq!(seen(&plan, "PATH"), Some(default_bin.as_str()));
    assert_eq!(seen(&plan, "CACHE"), Some("~/.cache/tools"));
}

// claim: ENV-10
#[test]
fn the_shell_is_named_for_the_prompt() {
    let world = World::new();
    let (default, cpp) = (prepared(&world, None), prepared(&world, Some("cpp")));
    let label = |prepared: &Prepared, place: &Place<'_>, host: &Host| {
        let plan = launch_plan(prepared, Command::Shell, place, host);
        (
            seen(&plan, GRIPSACK_SHELL).unwrap().to_owned(),
            seen(&plan, GRIPSACK_ROOT).unwrap().to_owned(),
        )
    };
    let api = "/work/api".to_owned();
    assert_eq!(
        label(&default, &project(), &caller()),
        ("api".to_owned(), api.clone())
    );
    assert_eq!(
        label(&cpp, &project(), &caller()),
        ("api:cpp".to_owned(), api.clone())
    );
    // The home workspace has no project to name.
    let dotfiles = "/home/u/dotfiles".to_owned();
    assert_eq!(
        label(&default, &home(), &caller()),
        ("default".to_owned(), dotfiles.clone())
    );
    assert_eq!(
        label(&cpp, &home(), &caller()),
        ("cpp".to_owned(), dotfiles)
    );
    // `run` sets them like `shell`.
    let plan = launch_plan(&cpp, tool(&[]), &project(), &caller());
    assert_eq!(seen(&plan, GRIPSACK_SHELL), Some("api:cpp"));

    // Inside another `grip shell` the names are replaced, not stacked: the
    // outer values are the caller's, and the launch's entries are set over
    // them.
    let nested = host(&[
        ("HOME", "/home/u"),
        ("PATH", "/outer/bin:/usr/bin"),
        ("GRIPSACK_SHELL", "web:node"),
        ("GRIPSACK_ROOT", "/work/web"),
    ]);
    assert_eq!(
        label(&cpp, &project(), &nested),
        ("api:cpp".to_owned(), api)
    );
    let plan = launch_plan(&cpp, Command::Shell, &project(), &nested);
    let names: Vec<&str> = variables(&plan).into_iter().map(|(name, _)| name).collect();
    assert_eq!(
        names.iter().filter(|name| **name == GRIPSACK_SHELL).count(),
        1
    );
    assert!(
        seen(&plan, "PATH")
            .unwrap()
            .ends_with("/bin:/outer/bin:/usr/bin")
    );
}

/// `Locks` that write down what is asked of them, with the number of
/// filesystem effects so far.
struct Logged<'a> {
    locks: &'a MemLocks,
    label: &'static str,
    fs: &'a MemFs,
    log: Rc<RefCell<Vec<(String, usize)>>>,
}

struct LoggedGuard {
    guard: Option<MemGuard>,
    said: String,
    log: Rc<RefCell<Vec<(String, usize)>>>,
}

impl Drop for LoggedGuard {
    fn drop(&mut self) {
        if self.guard.take().is_some() {
            self.log
                .borrow_mut()
                .push((format!("release {}", self.said), 0));
        }
    }
}

impl Logged<'_> {
    fn say(&self, what: &str, name: &Name) -> String {
        let said = format!("{} {}", self.label, name.as_os_str().to_str().unwrap());
        self.log
            .borrow_mut()
            .push((format!("{what} {said}"), self.fs.effects()));
        said
    }
}

impl Locks for Logged<'_> {
    type Guard = LoggedGuard;

    fn shared(&self, name: &Name) -> io::Result<LoggedGuard> {
        let said = self.say("shared", name);
        Ok(LoggedGuard {
            guard: Some(self.locks.shared(name)?),
            said,
            log: Rc::clone(&self.log),
        })
    }

    fn exclusive(&self, name: &Name) -> io::Result<LoggedGuard> {
        let said = self.say("exclusive", name);
        Ok(LoggedGuard {
            guard: Some(self.locks.exclusive(name)?),
            said,
            log: Rc::clone(&self.log),
        })
    }

    fn held(&self, name: &Name) -> io::Result<bool> {
        self.locks.held(name)
    }

    fn pass_on(&self, mut guard: LoggedGuard) -> io::Result<()> {
        self.log
            .borrow_mut()
            .push((format!("pass on {}", guard.said), self.fs.effects()));
        match guard.guard.take() {
            Some(inner) => self.locks.pass_on(inner),
            None => Ok(()),
        }
    }
}

/// `run` as `grip run -- tool` in the default environment: the error of the
/// fake's `exec`, which stands for "the process was replaced".
fn run(world: &World, command: Command) -> EnvError {
    let Err(error) = env::run(
        &resolved(None),
        command,
        &project(),
        &caller(),
        &world.launch_caps(),
    );
    error
}

fn replaced(error: &EnvError) -> bool {
    matches!(error, EnvError::Exec { source, .. } if MemSpawn::is_exec(source))
}

#[test]
fn the_protocol_is_the_models() {
    let world = World::new();
    let log = Rc::new(RefCell::new(Vec::new()));
    let logged = |locks, label| Logged {
        locks,
        label,
        fs: &world.fs,
        log: Rc::clone(&log),
    };
    let (locks, roots) = (logged(&world.locks, "locks"), logged(&world.roots, "roots"));
    let caps = env::LaunchCaps {
        sync: env::SyncCaps {
            progress: Default::default(),
            fs: &world.fs,
            net: &world.net,
            spool: &world.spool,
            locks: &locks,
            spawn: &world.spawn,
            helper: gripsack_engine::fetch::conda::helper::HelperProcess(&world.helper),
            host: &world.host,
            network: &world.network,
            state: &world.state,
            workspace: std::path::Path::new(support::env::WORKSPACE),
            mirrors: &[],
            limits: Default::default(),
            time: std::time::Duration::from_secs(60),
        },
        roots: &roots,
    };
    let before = world.fs.effects();
    let Err(error) = env::run(&resolved(None), tool(&[]), &project(), &caller(), &caps);
    assert!(replaced(&error), "{error}");
    let after = world.fs.effects();

    let log = log.borrow();
    let said: Vec<&str> = log.iter().map(|(said, _)| said.as_str()).collect();
    // LStart, (LPrepare, LWriteRoot), LPin, LExec. Nothing else is locked:
    // not the workspace, not the lifecycle (#432).
    assert_eq!(
        said,
        [
            "shared locks store",
            "exclusive roots 0",
            "release locks store",
            "pass on roots 0",
        ]
    );
    // Every write, the fetch and the root file among them, happened while
    // the store lock was held, and the root was written before it was locked.
    assert_eq!(log[0].1, before);
    assert_eq!(log[1].1, after);
    assert_eq!(world.names("roots/processes"), ["0"]);
    // One launch, after everything else: the program by its name.
    let launches = world.spawn.launches();
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0].program, "tool");
}

// The engine's half of ENV-6; the real descriptors are `e2e/test_roots.py`.
#[test]
fn a_root_is_live_exactly_while_its_process_is() {
    let world = World::new();
    assert!(replaced(&run(&world, tool(&[]))));
    let store = name(STORE_LOCK);
    assert!(!world.locks.held(&store).unwrap(), "released before exec");
    assert!(world.roots.held(&name("0")).unwrap(), "pinned across exec");

    // The root says what it keeps: the environment and its objects.
    let default = prepared(&world, None);
    assert_eq!(default.objects.len(), 1);
    assert_eq!(
        world.text("roots/processes", "0"),
        format!("env {}\n{}\n", default.digest, default.objects[0])
    );
    // What `gc` does: it takes the store lock alone, and a root is dead
    // when its lock can be taken.
    let gc = world.locks.exclusive(&store).unwrap();
    assert!(world.roots.held(&name("0")).unwrap());
    drop(gc);

    // A second process is a second root; the first one is untouched.
    assert!(replaced(&run(&world, Command::Shell)));
    assert_eq!(world.names("roots/processes"), ["0", "1"]);
    assert!(world.roots.held(&name("1")).unwrap());

    // The processes and their heirs exit: both roots are collectable.
    world.roots.exit();
    assert!(!world.roots.held(&name("0")).unwrap());
    assert!(!world.roots.held(&name("1")).unwrap());
    drop(world.roots.exclusive(&name("0")).unwrap());

    // The next number is the one after the greatest in use.
    assert!(replaced(&run(&world, tool(&[]))));
    assert_eq!(world.names("roots/processes"), ["0", "1", "2"]);
}

#[test]
fn a_launch_waits_for_gc_and_has_written_nothing() {
    let world = World::new();
    let gc = world.locks.exclusive(&name(STORE_LOCK)).unwrap();
    let error = run(&world, tool(&[]));
    assert!(
        matches!(&error, EnvError::Io(io) if io.kind() == ErrorKind::WouldBlock),
        "{error}"
    );
    assert!(world.net.requests().is_empty());
    assert!(world.names("roots/processes").is_empty());
    assert!(world.spawn.launches().is_empty());
    drop(gc);
    assert!(replaced(&run(&world, tool(&[]))));
}

#[test]
fn a_launch_that_fails_holds_nothing() {
    let store = name(STORE_LOCK);
    // The root cannot be locked: the store lock is let go, nothing starts.
    let world = World::new();
    world.roots.fail_next(Errno::IO);
    let error = run(&world, tool(&[]));
    assert!(matches!(&error, EnvError::Io(_)), "{error}");
    assert!(!world.locks.held(&store).unwrap());
    assert!(!world.roots.held(&name("0")).unwrap());
    assert!(world.spawn.launches().is_empty());

    // The root cannot be written.
    let world = World::new();
    let probe = World::new();
    prepared(&probe, None);
    world.fs.fail_at(probe.fs.effects(), Errno::NOSPC);
    let error = run(&world, tool(&[]));
    assert!(matches!(&error, EnvError::Io(_)), "{error}");
    assert!(!world.locks.held(&store).unwrap());
    assert!(world.spawn.launches().is_empty());

    // The program does not exist: `E0403`, naming it and the environment.
    let world = World::new();
    let error = run(
        &world,
        Command::Run {
            program: "absent".into(),
            args: Vec::new(),
        },
    );
    assert_eq!(error.code(), Some("E0403"));
    assert_eq!(
        error.to_string(),
        "`absent` is not a command of the environment `default` and is not on `PATH`"
    );
    assert!(!world.locks.held(&store).unwrap());
    // Any other failure of `exec` is said as it is.
    let world = World::new();
    world.spawn.fail_at(0, Errno::ACCES);
    let error = run(&world, tool(&[]));
    assert!(
        matches!(&error, EnvError::Exec { program, .. } if program == "tool"),
        "{error}"
    );
    assert_eq!(error.code(), None);
}
