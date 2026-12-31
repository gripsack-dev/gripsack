//! Spec: docs/spec/env.md
//!
//! The launch: what `launch_plan` sets (`ENV-3`, `ENV-10`), and the protocol
//! of `run` as `models/Launch.tla` has it: the store lock, shared; prepare;
//! the root and its lock; the store lock released; `exec`.

mod support;

use gripsack_engine::env::launch::{
    FALLBACK_SHELL, GRIP_ENV, GRIPSACK_ENV_ID, GRIPSACK_ROOT, GRIPSACK_SHELL,
};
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
        name: None,
        dir: Path::new("/work/api/src"),
    }
}

fn home() -> Place<'static> {
    Place {
        workspace: Path::new("/home/u/dotfiles"),
        project: false,
        name: None,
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
        declared: false,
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
    let cpp_id = cpp.digest.id();
    assert_eq!(cpp_id, format!("1-{}", &cpp.digest.to_string()[..16]));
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
            (GRIPSACK_ENV_ID, cpp_id.as_str()),
        ]
    );

    // The default environment has neither `CC` nor `gcc`.
    let default = prepared(&world, None);
    let plan = launch_plan(&default, Command::Shell, &project(), &caller());
    assert_eq!(plan.program, "/bin/zsh");
    assert!(plan.args.is_empty());
    let default_bin = format!("{STATE}/envs/{}/bin", default.digest);
    let default_id = default.digest.id();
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
            (GRIPSACK_ENV_ID, default_id.as_str()),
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
    // An explicit top-level `name` overrides the directory name (#690).
    let named = Place {
        name: Some("lc-cpp"),
        ..project()
    };
    assert_eq!(
        label(&default, &named, &caller()),
        ("lc-cpp".to_owned(), api.clone())
    );
    assert_eq!(
        label(&cpp, &named, &caller()),
        ("lc-cpp:cpp".to_owned(), api.clone())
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
            downloads: env::Downloads {
                mirrors: &[],
                limits: Default::default(),
                time: std::time::Duration::from_secs(60),
            },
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
            declared: false,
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

// claim: STORE-23
#[test]
fn launcher_argv_is_exact() {
    use gripsack_engine::port::{Fs, FsRead, MemFs, Name, Permissions};
    use gripsack_engine::store::launcher::{RenderedWord, build_script, render};
    use gripsack_manifest::diag::Sources;
    use gripsack_manifest::lock::{
        Lock, LockedLaunch, LockedLaunchArg, LockedLaunchProgram, LockedTool, Platform,
    };
    use gripsack_manifest::model::Source;
    use gripsack_manifest::names::{CommandName, RelPath, ToolName};
    use gripsack_manifest::resolve::{HostFacts, resolve};
    use gripsack_manifest::spec;
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt as _;
    use std::process::Command as HostCommand;

    let tmp = std::env::temp_dir().join(format!("gripsack-launcher-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    // Real POSIX argv recorder: prints each argv element NUL-delimited.
    let recorder = tmp.join("record-argv");
    std::fs::write(
        &recorder,
        "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\0' \"$a\"; done\n",
    )
    .unwrap();
    std::fs::set_permissions(&recorder, std::fs::Permissions::from_mode(0o755)).unwrap();

    // A decoy recorder earlier on PATH must never be invoked.
    let decoy_dir = tmp.join("decoy");
    std::fs::create_dir_all(&decoy_dir).unwrap();
    let decoy = decoy_dir.join("record-argv");
    std::fs::write(&decoy, "#!/bin/sh\necho DECOY; exit 99\n").unwrap();
    std::fs::set_permissions(&decoy, std::fs::Permissions::from_mode(0o755)).unwrap();

    let run_script = |script: &[u8], home: Option<&str>, caller_args: &[&str]| {
        let path = tmp.join("launcher.sh");
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut cmd = HostCommand::new("/bin/sh");
        cmd.arg(&path).args(caller_args).env_clear();
        cmd.env("PATH", decoy_dir.as_os_str());
        if let Some(home) = home {
            cmd.env("HOME", home);
        }
        cmd.output().unwrap()
    };

    let split_nul = |bytes: &[u8]| -> Vec<Vec<u8>> {
        if bytes.is_empty() {
            return Vec::new();
        }
        assert_eq!(bytes.last(), Some(&0), "expected trailing NUL");
        bytes[..bytes.len() - 1]
            .split(|&b| b == 0)
            .map(|s| s.to_vec())
            .collect()
    };

    // 1. Adversarial boundary characters: spaces, empty strings, quotes, $,
    //    backticks, globs, leading `-`, backslashes, newlines, tabs, UTF-8.
    let adversarial: Vec<&str> = vec![
        "",
        " ",
        "two words",
        "'single'",
        "\"double\"",
        "it's a $HOME $(echo pwn) `id` test",
        "-n",
        "-e",
        "--",
        "*",
        "?",
        "[a-z]",
        "line1\nline2\ttab\\slash",
        "café",
    ];
    let home_dir = tmp.join("my home '$dir'");
    std::fs::create_dir_all(&home_dir).unwrap();
    let home_str = home_dir.to_str().unwrap();

    let mut fixed: Vec<RenderedWord> = adversarial
        .iter()
        .map(|s| RenderedWord::Literal(s.as_bytes().to_vec()))
        .collect();
    fixed.push(RenderedWord::Home {
        prefix: b"pycache_prefix=".to_vec(),
        rel: b".cache/grip-py".to_vec(),
    });
    fixed.push(RenderedWord::Home {
        prefix: Vec::new(),
        rel: b"dir with spaces/sub".to_vec(),
    });
    let caller: Vec<&str> = vec!["", "-n", "caller 'arg' $HOME *", "a\nb"];
    let script = render(recorder.as_os_str().as_encoded_bytes(), &fixed);
    let out = run_script(&script, Some(home_str), &caller);
    assert!(
        out.status.success(),
        "launcher failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut expected: Vec<Vec<u8>> = adversarial.iter().map(|s| s.as_bytes().to_vec()).collect();
    expected.push(format!("pycache_prefix={home_str}/.cache/grip-py").into_bytes());
    expected.push(format!("{home_str}/dir with spaces/sub").into_bytes());
    expected.extend(caller.iter().map(|s| s.as_bytes().to_vec()));
    assert_eq!(split_nul(&out.stdout), expected);

    // 2. Deterministic PRNG property sweep over arbitrary non-NUL bytes.
    let alphabet: &[u8] = b"abcXYZ019 '\"$\\`*?[]-=\n\t/#;&|<>()";
    let mut state: u64 = 0x5707_2301_u64;
    let mut next = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        state >> 33
    };
    for _ in 0..40 {
        let count = (next() % 6) as usize;
        let mut words = Vec::with_capacity(count);
        let mut exp = Vec::with_capacity(count + 2);
        for _ in 0..count {
            let len = (next() % 24) as usize;
            let bytes: Vec<u8> = (0..len)
                .map(|_| alphabet[(next() as usize) % alphabet.len()])
                .collect();
            exp.push(bytes.clone());
            words.push(RenderedWord::Literal(bytes));
        }
        let c1 = "caller 1 'x' $PATH";
        let c2 = "";
        exp.push(c1.as_bytes().to_vec());
        exp.push(c2.as_bytes().to_vec());
        let rendered = render(recorder.as_os_str().as_encoded_bytes(), &words);
        let output = run_script(&rendered, Some(home_str), &[c1, c2]);
        assert!(
            output.status.success(),
            "PRNG case failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(split_nul(&output.stdout), exp);
    }

    // 3. `{ home }` fails closed on absent, empty, or relative HOME without
    //    creating the referenced path.
    let home_only = render(
        recorder.as_os_str().as_encoded_bytes(),
        &[RenderedWord::Home {
            prefix: b"--cache=".to_vec(),
            rel: b".cache/never-created".to_vec(),
        }],
    );
    for bad_home in [None, Some(""), Some("relative/home")] {
        let out = run_script(&home_only, bad_home, &[]);
        assert!(
            !out.status.success(),
            "expected failure for HOME={bad_home:?}"
        );
    }
    assert!(!home_dir.join(".cache/never-created").exists());

    // 4. Deterministic derived tree digest & in-tree verification (non-executable
    //    program refused, escaping symlink refused, valid internal link accepted).
    let fs = MemFs::new();
    let ws_root = std::path::Path::new("/ws");
    let state_root = std::path::Path::new("/state");
    let root_dir = fs.root().unwrap();
    fs.create_dir(
        &root_dir,
        &Name::new("ws").unwrap(),
        Permissions::new(0o755),
    )
    .unwrap();
    let ws_dir = fs.open_dir(&root_dir, &Name::new("ws").unwrap()).unwrap();
    fs.create_dir(&ws_dir, &Name::new("rt").unwrap(), Permissions::new(0o755))
        .unwrap();
    let rt_dir = fs.open_dir(&ws_dir, &Name::new("rt").unwrap()).unwrap();
    fs.create_dir(&rt_dir, &Name::new("bin").unwrap(), Permissions::new(0o755))
        .unwrap();
    let rt_bin = fs.open_dir(&rt_dir, &Name::new("bin").unwrap()).unwrap();
    let mut exe = fs
        .create_file(
            &rt_bin,
            &Name::new("node").unwrap(),
            Permissions::new(0o755),
        )
        .unwrap();
    fs.write(&mut exe, b"#!/bin/sh\n").unwrap();
    let mut non_exe = fs
        .create_file(
            &rt_bin,
            &Name::new("script.js").unwrap(),
            Permissions::new(0o644),
        )
        .unwrap();
    fs.write(&mut non_exe, b"console.log(1)\n").unwrap();
    // Valid internal symlink & escaping symlink
    fs.symlink(
        &rt_bin,
        &Name::new("node-link").unwrap(),
        std::path::Path::new("node"),
    )
    .unwrap();
    fs.symlink(
        &rt_bin,
        &Name::new("escape").unwrap(),
        std::path::Path::new("../../../etc/passwd"),
    )
    .unwrap();

    let toml = r#"
[tools]
rt = { path = "rt", bin = [{ srv = { run = [{ path = "bin/node-link" }, { path = "bin/script.js" }] } }] }
"#;
    let mut sources = Sources::new();
    let m = gripsack_manifest::read(sources.add("gripsack.toml", toml), toml).unwrap();
    let rt_name = ToolName::new("rt").unwrap();
    let srv_cmd = CommandName::new("srv").unwrap();
    let mut launch_map = BTreeMap::new();
    launch_map.insert(
        srv_cmd.clone(),
        LockedLaunch {
            program: LockedLaunchProgram {
                tool: rt_name.clone(),
                path: RelPath::new("bin/node-link").unwrap(),
            },
            args: vec![LockedLaunchArg::Path {
                tool: rt_name.clone(),
                path: RelPath::new("bin/script.js").unwrap(),
                prefix: None,
            }],
        },
    );
    let lock = Lock {
        tools: vec![LockedTool {
            name: rt_name.clone(),
            source: Source::Path(RelPath::new("rt").unwrap()),
            requirement: None,
            spec: spec::digest(&m, &rt_name, &m.tool(&rt_name).unwrap().value),
            version: String::new(),
            inferred: Vec::new(),
            channels: Vec::new(),
            platform: Platform {
                launch: launch_map,
                ..Platform::default()
            },
            raw: None,
        }],
        ..Lock::default()
    };
    let env = resolve(&m, &lock, None, &HostFacts::default()).unwrap();
    let resolved_launcher = env.launchers.get(&srv_cmd).unwrap();
    let (b1, d1) = build_script(
        &fs,
        &srv_cmd,
        resolved_launcher,
        &env.tools,
        state_root,
        ws_root,
        true,
    )
    .unwrap();
    let (b2, d2) = build_script(
        &fs,
        &srv_cmd,
        resolved_launcher,
        &env.tools,
        state_root,
        ws_root,
        true,
    )
    .unwrap();
    assert_eq!(b1, b2);
    assert_eq!(d1, d2);

    // Non-executable script as PROGRAM must be refused.
    let mut bad_prog = resolved_launcher.clone();
    bad_prog.launch.program.path = RelPath::new("bin/script.js").unwrap();
    let err = build_script(
        &fs, &srv_cmd, &bad_prog, &env.tools, state_root, ws_root, true,
    )
    .unwrap_err();
    assert!(err.contains("not executable"), "{err}");

    // Symlink escaping the tool tree must be refused.
    let mut bad_link = resolved_launcher.clone();
    bad_link.launch.args = vec![LockedLaunchArg::Path {
        tool: rt_name,
        path: RelPath::new("bin/escape").unwrap(),
        prefix: None,
    }];
    let err = build_script(
        &fs, &srv_cmd, &bad_link, &env.tools, state_root, ws_root, true,
    )
    .unwrap_err();
    assert!(err.contains("escapes"), "{err}");

    let _ = std::fs::remove_dir_all(&tmp);
}

// claim: ENV-15
#[test]
fn declared_runs_only_environment_command() {
    let world = World::new();
    let prep = prepared(&world, None);
    let plain = launch_plan(
        &prep,
        Command::Run {
            program: "hello".into(),
            args: vec!["--flag".into()],
            declared: false,
        },
        &project(),
        &caller(),
    );
    assert_eq!(plain.program, OsString::from("hello"));
    assert_eq!(plain.args, vec![OsString::from("--flag")]);

    let declared = launch_plan(
        &prep,
        Command::Run {
            program: "hello".into(),
            args: vec!["--flag".into()],
            declared: true,
        },
        &project(),
        &caller(),
    );
    assert_eq!(declared.program, prep.bin.join("hello").into_os_string());
    assert_eq!(declared.args, vec![OsString::from("--flag")]);
    assert_eq!(seen(&declared, "PATH"), seen(&plain, "PATH"));
}

// claim: ENV-16
#[test]
fn tool_value_is_leased() {
    use gripsack_manifest::diag::Sources;
    use gripsack_manifest::lock;
    use gripsack_manifest::resolve::{HostFacts, resolve};
    use gripsack_manifest::spec;
    use support::Item;
    use support::env::{tree_of, url};

    let lib_archive = support::tarball(&[Item::File("lib/libfmt.a", b"fmt-archive", 0o644)]);
    let lib_url = url("fmt");
    let lib_sha = gripsack_engine::store::Sha256::of(&lib_archive);
    let lib_tree = tree_of("fmt", &lib_archive);
    let mut world = World::new();
    world.net = world.net.serve(&lib_url, lib_archive);

    let toml = format!(
        "[tools]\nfmt = {{ url = \"{lib_url}\", bin = [] }}\n\n[env]\nFMT_ROOT = {{ tool = \"fmt\" }}\nFMT_LIB = {{ tool = \"fmt\", path = \"lib/*.a\" }}\nPREFIXES = [{{ tool = \"fmt\" }}, \"~/local\"]\n"
    );
    let mut sources = Sources::new();
    let mf = sources.add("gripsack.toml", &toml);
    let manifest = gripsack_manifest::read(mf, &toml).unwrap();
    let fmt_name = gripsack_manifest::names::ToolName::new("fmt").unwrap();
    let fmt_spec = spec::digest(
        &manifest,
        &fmt_name,
        &manifest.tool(&fmt_name).unwrap().value,
    );
    let lock_toml = format!(
        "version = 1\n\n[[tool]]\nname = \"fmt\"\nsource = \"url:{lib_url}\"\nspec = \"{fmt_spec}\"\n\n[tool.linux-x86_64]\nurl = \"{lib_url}\"\nsha256 = \"{lib_sha}\"\ntree = \"{lib_tree}\"\nstrip = 0\nbin = {{}}\n"
    );
    let lf = sources.add("gripsack.lock", &lock_toml);
    let locked = lock::read(lf, &lock_toml).unwrap();
    let resolved = resolve(&manifest, &locked, None, &HostFacts::default()).unwrap();

    let prep = prepare(&resolved, &world.sync_caps()).unwrap();
    // The `bin = []` library tool's store tree is pinned in `prep.objects`!
    assert!(prep.objects.contains(&lib_tree));
    let plan = launch_plan(&prep, Command::Shell, &project(), &caller());
    let expected_root = format!("{STATE}/store/{lib_tree}");
    assert_eq!(seen(&plan, "FMT_ROOT"), Some(expected_root.as_str()));
    assert_eq!(
        seen(&plan, "FMT_LIB"),
        Some(format!("{expected_root}/lib/libfmt.a").as_str())
    );
    assert_eq!(
        seen(&plan, "PREFIXES"),
        Some(format!("{expected_root}:/home/u/local").as_str())
    );

    // Run through `env::run` and verify the process lease file lists `lib_tree`.
    let err = env::run(
        &resolved,
        Command::Shell,
        &project(),
        &caller(),
        &world.launch_caps(),
    )
    .unwrap_err();
    assert!(replaced(&err));
    let lease = world.text("roots/processes", "0");
    assert!(lease.contains(&lib_tree.to_string()), "lease:\n{lease}");
}

// claim: VIEW-2
#[test]
fn project_tool_view_lifecycle_and_conflict() {
    use gripsack_engine::port::{Fs, FsRead};
    use gripsack_manifest::diag::Sources;
    use gripsack_manifest::lock;
    use gripsack_manifest::resolve::{HostFacts, resolve};
    use gripsack_manifest::spec;
    use support::Item;
    use support::env::{WORKSPACE, tree_of, url};

    let v1_tar = support::tarball(&[Item::File("include/fmt.h", b"v1\n", 0o644)]);
    let v2_tar = support::tarball(&[Item::File("include/fmt.h", b"v2\n", 0o644)]);
    let lib_url_v1 = url("fmt-v1");
    let lib_url_v2 = url("fmt-v2");
    let sha_v1 = gripsack_engine::store::Sha256::of(&v1_tar);
    let sha_v2 = gripsack_engine::store::Sha256::of(&v2_tar);
    let tree_v1 = tree_of("fmt-v1", &v1_tar);
    let tree_v2 = tree_of("fmt-v2", &v2_tar);

    let mut world = World::new();
    world.net = world
        .net
        .serve(&lib_url_v1, v1_tar)
        .serve(&lib_url_v2, v2_tar);

    // Create project workspace directory on MemFs.
    let ws = Path::new(WORKSPACE);
    let mut cur = world.fs.root().unwrap();
    for seg in WORKSPACE.split('/').filter(|s| !s.is_empty()) {
        let seg_name = name(seg);
        let _ = world.fs.create_dir(
            &cur,
            &seg_name,
            gripsack_engine::port::Permissions::new(0o755),
        );
        cur = world.fs.open_dir(&cur, &seg_name).unwrap();
    }

    let make_env = |tool_paths: bool,
                    url_str: &str,
                    sha: gripsack_engine::store::Sha256,
                    tree: gripsack_engine::store::Sha256,
                    env_name: Option<&str>| {
        let prefix = if tool_paths {
            "tool_paths = true\n\n"
        } else {
            ""
        };
        let toml = format!(
            "{prefix}[tools]\nfmt = {{ url = \"{url_str}\", bin = [] }}\n\n[environments.alt.tools]\n"
        );
        let mut sources = Sources::new();
        let mf = sources.add("gripsack.toml", &toml);
        let manifest = gripsack_manifest::read(mf, &toml).unwrap();
        let fmt_name = gripsack_manifest::names::ToolName::new("fmt").unwrap();
        let fmt_spec = spec::digest(
            &manifest,
            &fmt_name,
            &manifest.tool(&fmt_name).unwrap().value,
        );
        let lock_toml = format!(
            "version = 1\n\n[[tool]]\nname = \"fmt\"\nsource = \"url:{url_str}\"\nspec = \"{fmt_spec}\"\n\n[tool.linux-x86_64]\nurl = \"{url_str}\"\nsha256 = \"{sha}\"\ntree = \"{tree}\"\nstrip = 0\nbin = {{}}\n"
        );
        let lf = sources.add("gripsack.lock", &lock_toml);
        let locked = lock::read(lf, &lock_toml).unwrap();
        let env_arg = env_name.map(|e| gripsack_manifest::names::EnvName::new(e).unwrap());
        resolve(&manifest, &locked, env_arg.as_ref(), &HostFacts::default()).unwrap()
    };

    // 1. `EnvDigest` distinguishes `bin = []` tool trees when `tool_paths = true`,
    //    while opt-out environments keep identical digests regardless of `bin = []`.
    let opt_out_v1 = make_env(false, &lib_url_v1, sha_v1, tree_v1, None);
    let opt_out_v2 = make_env(false, &lib_url_v2, sha_v2, tree_v2, None);
    assert_eq!(opt_out_v1.digest, opt_out_v2.digest);
    let opt_in_v1 = make_env(true, &lib_url_v1, sha_v1, tree_v1, None);
    let opt_in_v2 = make_env(true, &lib_url_v2, sha_v2, tree_v2, None);
    assert_ne!(opt_in_v1.digest, opt_in_v2.digest);
    assert_ne!(opt_in_v1.digest, opt_out_v1.digest);

    // 2. Opt-out `sync` creates no `.gripsack` directory.
    env::sync(&opt_out_v1, &world.sync_caps()).unwrap();
    assert!(world.fs.metadata(&cur, &name(".gripsack")).is_err());

    // 3. Opt-in `sync` creates `.gripsack/tools` -> `$GRIPSACK_HOME/views/<HASH>`
    //    -> `$GRIPSACK_HOME/envs/<DIGEST>/tools` containing `fmt` (`bin = []`).
    let prep_v1 = env::sync(&opt_in_v1, &world.sync_caps()).unwrap();
    let dot_dir = world.fs.open_dir(&cur, &name(".gripsack")).unwrap();
    assert!(
        world
            .fs
            .metadata(&dot_dir, &name(".gripsack-managed"))
            .is_ok()
    );
    let link_target = world.fs.read_link(&dot_dir, &name("tools")).unwrap();
    let expected_key = gripsack_engine::env::roots::project_name(ws, "default").unwrap();
    let expected_ptr = Path::new(STATE).join("views").join(expected_key.as_path());
    assert_eq!(link_target, expected_ptr);
    let reached_tools =
        gripsack_engine::workspace::physical_path(&world.fs, &ws.join(".gripsack/tools/fmt"))
            .unwrap();
    assert_eq!(
        reached_tools,
        Path::new(STATE).join("store").join(tree_v1.to_string())
    );

    // 4. Named env `alt` creates `.gripsack/environments/alt/tools` without moving default!
    let opt_in_alt = make_env(true, &lib_url_v2, sha_v2, tree_v2, Some("alt"));
    env::sync(&opt_in_alt, &world.sync_caps()).unwrap();
    let reached_alt = gripsack_engine::workspace::physical_path(
        &world.fs,
        &ws.join(".gripsack/environments/alt/tools/fmt"),
    )
    .unwrap();
    assert_eq!(
        reached_alt,
        Path::new(STATE).join("store").join(tree_v2.to_string())
    );
    // Default still points at v1!
    let reached_still_v1 =
        gripsack_engine::workspace::physical_path(&world.fs, &ws.join(".gripsack/tools/fmt"))
            .unwrap();
    assert_eq!(
        reached_still_v1,
        Path::new(STATE).join("store").join(tree_v1.to_string())
    );

    // 5. Updating default to v2 switches `.gripsack/tools/fmt` to v2 and narrows project root.
    let prep_v2 = env::sync(&opt_in_v2, &world.sync_caps()).unwrap();
    assert_ne!(prep_v1.digest, prep_v2.digest);
    let reached_v2 =
        gripsack_engine::workspace::physical_path(&world.fs, &ws.join(".gripsack/tools/fmt"))
            .unwrap();
    assert_eq!(
        reached_v2,
        Path::new(STATE).join("store").join(tree_v2.to_string())
    );
    let root_text = world.text("roots/projects", expected_key.as_os_str().to_str().unwrap());
    assert!(
        root_text.contains(&format!("env {}", prep_v2.digest)),
        "{root_text}"
    );
    assert!(
        !root_text.contains(&format!("env {}", prep_v1.digest)),
        "{root_text}"
    );

    // 6. Foreign/unowned `.gripsack` (missing `.gripsack-managed`) is refused (`E0501`) untouched.
    world
        .fs
        .unlink(&dot_dir, &name(".gripsack-managed"))
        .unwrap();
    let conflict = env::sync(&opt_in_v1, &world.sync_caps()).unwrap_err();
    assert_eq!(conflict.code(), Some("E0501"), "got {conflict}");
    // Pointer was NOT moved back to v1.
    let still_v2 =
        gripsack_engine::workspace::physical_path(&world.fs, &ws.join(".gripsack/tools/fmt"))
            .unwrap();
    assert_eq!(
        still_v2,
        Path::new(STATE).join("store").join(tree_v2.to_string())
    );
}

/// `prepend` and `append` lie around the caller's value, the environment's
/// commands stay first in `PATH`, and what is unset is taken from `exec`.
// claim: ENV-18
#[test]
fn a_variable_extends_the_callers() {
    use gripsack_engine::session::{ResolvedPart, ResolvedVar};

    let world = World::new();
    let mut cpp = prepared(&world, Some("cpp"));
    let bin = format!("{STATE}/envs/{}/bin", cpp.digest);
    let literal = |text: &str| ResolvedPart::Literal(text.to_owned());
    let around = |before: ResolvedPart, after: ResolvedPart| {
        ResolvedVar::Parts(vec![before, ResolvedPart::Caller, after])
    };
    cpp.vars = vec![
        ("LESS".to_owned(), ResolvedVar::Unset),
        ("MANPATH".to_owned(), around(literal("/a"), literal("/z"))),
        ("NOTHING".to_owned(), around(literal("/a"), literal("/z"))),
        (
            "PATH".to_owned(),
            around(
                ResolvedPart::UnderHome("bin".to_owned()),
                literal("/opt/bin"),
            ),
        ),
    ];
    let caller = host(&[
        ("HOME", "/home/u"),
        ("PATH", "/usr/bin:/bin"),
        ("MANPATH", "/man:"),
        ("NOTHING", ""),
        ("LESS", "-R"),
    ]);
    let plan = launch_plan(&cpp, tool(&[]), &project(), &caller);
    assert_eq!(seen(&plan, "MANPATH"), Some("/a:/man::/z"));
    assert_eq!(seen(&plan, "NOTHING"), Some("/a:/z"));
    assert_eq!(
        seen(&plan, "PATH"),
        Some(format!("{bin}:/home/u/bin:/usr/bin:/bin:/opt/bin").as_str())
    );
    assert_eq!(seen(&plan, "LESS"), None);
    assert_eq!(plan.unset, ["LESS"]);
}
