//! Spec: docs/spec/env.md
//!
//! `prepare` and `sync` against the fakes: what reaches the store and
//! `envs/DIGEST`, what a second run costs, and what a refusal leaves.

mod support;

use gripsack_engine::env::{
    self, Downloads, EnvError, Prepared, STORE_LOCK, State, SyncCaps, host_facts, open_state,
    prepare,
};
use gripsack_engine::fetch::limits::FetchLimits;
use gripsack_engine::port::{
    Errno, Fs, FsRead, Host, Locks, MemDir, MemFs, MemLocks, MemNet, MemSpawn, MemSpool,
    NetSettings, ObjectKind, Permissions, Status,
};
use gripsack_engine::store::Sha256;
use gripsack_engine::store::directory;
use gripsack_kernel::mirror::Rule;
use gripsack_manifest::names::EnvName;
use gripsack_manifest::resolve::{HostFacts, resolve};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use support::env::{
    MANIFEST, STATE, World, archive, block, manifest, read_lock, resolved, settled, tree_of, url,
};
use support::name;

/// Requests in a stable order, for fills that run concurrently.
fn sorted(mut requests: Vec<String>) -> Vec<String> {
    requests.sort();
    requests
}

#[test]
fn an_environment_is_fetched_and_linked_by_digest() {
    let world = World::new();
    let cpp = resolved(Some("cpp"));
    let prepared = prepare(&cpp, &world.sync_caps()).unwrap();

    // Both objects are in the store, sealed, under the trees the lock names.
    let trees = [
        tree_of("gcc", &archive("gcc")),
        tree_of("tool", &archive("tool")),
    ];
    let mut wanted = trees.to_vec();
    wanted.sort();
    assert_eq!(prepared.objects, wanted);
    let mut names: Vec<String> = wanted.iter().map(Sha256::to_string).collect();
    names.sort();
    assert_eq!(world.names("store"), names);
    assert!(world.names("staging").is_empty());
    // Independent fills run concurrently (#637): which request goes out
    // first is not part of the contract, publication order is.
    assert_eq!(sorted(world.net.requests()), [url("gcc"), url("tool")]);

    // `envs/DIGEST`: one link per command, to the program in the store.
    let digest = cpp.digest.to_string();
    assert_eq!(prepared.name, "cpp");
    assert_eq!(
        prepared.bin,
        PathBuf::from(format!("{STATE}/envs/{digest}/bin"))
    );
    assert_eq!(world.names("envs"), std::slice::from_ref(&digest));
    assert_eq!(
        world.names(&format!("envs/{digest}")),
        ["bin", "env.fish", "env.sh"]
    );
    assert_eq!(world.names(&format!("envs/{digest}/bin")), ["gcc", "tool"]);
    let bin = world.dir(&format!("envs/{digest}/bin"));
    for (command, tree) in [("gcc", trees[0]), ("tool", trees[1])] {
        assert_eq!(
            world.fs.metadata(&bin, &name(command)).unwrap().kind,
            ObjectKind::Symlink
        );
        assert_eq!(
            world.fs.read_link(&bin, &name(command)).unwrap(),
            PathBuf::from(format!("{STATE}/store/{tree}/bin/{command}"))
        );
    }
    assert_eq!(
        world.text(&format!("envs/{digest}"), "env.sh"),
        "export CACHE=\"$HOME\"/'.cache/tools'\nexport CC='gcc'\nexport EDITOR='hx'\n"
    );
    assert_eq!(
        world.text(&format!("envs/{digest}"), "env.fish"),
        "set -gx CACHE \"$HOME\"/'.cache/tools'\nset -gx CC 'gcc'\nset -gx EDITOR 'hx'\n"
    );
    // Only the owner: the directory holds the values of `[env]`.
    let envs = world.dir("envs");
    assert_eq!(
        world
            .fs
            .metadata(&envs, &name(&digest))
            .unwrap()
            .permissions
            .bits(),
        0o700
    );
    let root = world.dir(&format!("envs/{digest}"));
    assert_eq!(
        world
            .fs
            .metadata(&root, &name("env.sh"))
            .unwrap()
            .permissions
            .bits(),
        0o600
    );
}

#[test]
fn a_second_run_requests_nothing_and_writes_nothing() {
    let world = World::new();
    let default = resolved(None);
    let first = prepare(&default, &world.sync_caps()).unwrap();
    let (requests, effects) = (world.net.requests().len(), world.fs.effects());
    assert_eq!(requests, 1, "only the tool of the default environment");
    assert_eq!(prepare(&default, &world.sync_caps()).unwrap(), first);
    assert_eq!(world.net.requests().len(), requests);
    assert_eq!(world.fs.effects(), effects);

    // Another environment is another directory; the first one is not edited.
    let cpp = prepare(&resolved(Some("cpp")), &world.sync_caps()).unwrap();
    assert_ne!(cpp.digest, first.digest);
    assert_eq!(world.names("envs").len(), 2);
    assert_eq!(
        world.net.requests().len(),
        2,
        "`tool` was not requested again"
    );
}

#[test]
fn a_prepared_directory_is_derived_state() {
    let world = World::new();
    let default = resolved(None);
    let first = prepare(&default, &world.sync_caps()).unwrap();
    let digest = first.digest.to_string();
    world
        .fs
        .remove_tree(&world.dir("envs"), &name(&digest))
        .unwrap();
    assert_eq!(prepare(&default, &world.sync_caps()).unwrap(), first);
    assert_eq!(world.names(&format!("envs/{digest}/bin")), ["tool"]);
    assert_eq!(
        world.net.requests().len(),
        1,
        "the store still held the tool"
    );
}

#[test]
fn a_download_that_is_not_the_locks_is_refused_and_nothing_is_prepared() {
    let world = World::new();
    let m = manifest(MANIFEST);
    let body = archive("tool");
    let lock = read_lock(&[block(
        &m,
        "tool",
        Sha256::of(b"other"),
        tree_of("tool", &body),
    )]);
    let env = resolve(&m, &lock, None, &HostFacts::default()).unwrap();
    let error = prepare(&env, &world.sync_caps()).unwrap_err();
    assert_eq!(error.code(), Some("E0301"), "{error}");
    assert!(
        error.to_string().starts_with("`tool` was not fetched: "),
        "{error}"
    );
    assert!(world.names("store").is_empty());
    assert!(world.names("envs").is_empty());
    assert!(world.names("staging").is_empty());
}

#[test]
fn a_conda_tool_whose_helper_cannot_be_had_is_e0307_and_publishes_nothing() {
    let world = World::new();
    let text = format!("{MANIFEST}\n[environments.py.tools]\npython = \"conda:python\"\n");
    let m = manifest(&text);
    let spec = support::env::spec_of(&m, "python");
    let conda = format!(
        r#"
[[pin]]
name = "python"
source = "conda:python"
spec = "{spec}"
channels = ["conda-forge"]

[pin.linux-x86_64]
version = "3.13.1"
trust_grade = "upstream_digest"
bin = {{ python = "bin/python" }}
packages = [
  {{ name = "python", version = "3.13.1", build = "h9a34b6e_5_cp313", url = "https://conda.anaconda.org/conda-forge/linux-64/python-3.13.1-h9a34b6e_5_cp313.conda", sha256 = "11a4a60b518bf24989d481468076e5d5982884626aed9faeb35b8576fcd223e1" }},
]
"#
    );
    let body = archive("tool");
    let lock = read_lock(&[
        conda,
        block(&m, "tool", Sha256::of(&body), tree_of("tool", &body)),
    ]);
    let env = resolve(
        &m,
        &lock,
        Some(&EnvName::new("py").unwrap()),
        &HostFacts::default(),
    )
    .unwrap();
    // No `GRIPSACK_CONDA_HELPER`, and the release's helper cannot be
    // downloaded.
    let error = prepare(&env, &world.sync_caps()).unwrap_err();
    assert!(
        matches!(&error, EnvError::Conda { tool, .. } if tool == "python"),
        "{error}"
    );
    assert_eq!(error.code(), Some("E0307"));
    assert!(error.to_string().contains("gripsack-conda-"), "{error}");
    assert!(world.names("store").is_empty());
    assert!(world.names("staging").is_empty());
}

#[test]
fn a_failure_while_the_directory_is_built_leaves_no_directory() {
    let world = World::new();
    let default = resolved(None);
    // Find how many effects a whole run has, then cut each of the last ones:
    // the links, the two files, the syncs and the rename.
    let whole = {
        let probe = World::new();
        prepare(&default, &probe.sync_caps()).unwrap();
        probe.fs.effects()
    };
    let start = world.fs.effects();
    let digest = default.digest.to_string();
    for cut in (start..whole).rev().take(12) {
        let world = World::new();
        world.fs.fail_at(cut, Errno::IO);
        if prepare(&default, &world.sync_caps()).is_ok() {
            continue;
        }
        let envs = world.names("envs");
        assert!(
            envs.is_empty() || world.names(&format!("envs/{digest}")).len() == 3,
            "cut {cut}: {envs:?}"
        );
        // The next run finishes the work.
        let prepared = prepare(&default, &world.sync_caps()).unwrap();
        assert_eq!(world.names(&format!("envs/{digest}/bin")), ["tool"]);
        assert_eq!(prepared.objects.len(), 1);
    }
}

#[test]
fn sync_holds_the_store_lock_shared_and_lets_go() {
    let world = World::new();
    let default = resolved(None);
    let store = name(STORE_LOCK);

    // `gc` is deleting: a sync would wait, and has done nothing yet.
    let gc = world.locks.exclusive(&store).unwrap();
    let error = env::sync(&default, &world.sync_caps()).unwrap_err();
    assert!(
        matches!(&error, EnvError::Io(io) if io.kind() == ErrorKind::WouldBlock),
        "{error}"
    );
    assert!(world.net.requests().is_empty());
    assert!(world.names("store").is_empty());
    drop(gc);

    // Beside another reader it goes on, and afterwards holds nothing.
    let reader = world.locks.shared(&store).unwrap();
    env::sync(&default, &world.sync_caps()).unwrap();
    drop(reader);
    assert!(!world.locks.held(&store).unwrap());
    // It never asks for the lifecycle lock (#432).
    assert!(!world.locks.held(&name("lifecycle")).unwrap());
}

#[test]
fn the_state_directory_is_made_with_its_parents_and_found_through_a_link() {
    let fs = MemFs::new();
    let state = open_state(&fs, Path::new("/home/u/.local/share/gripsack")).unwrap();
    assert_eq!(state.path(), Path::new("/home/u/.local/share/gripsack"));
    let root = fs.root().unwrap();
    let mut dir = root;
    for part in ["home", "u", ".local", "share", "gripsack"] {
        dir = fs.open_dir(&dir, &name(part)).unwrap();
    }
    assert_eq!(
        fs.read_dir(&dir).unwrap(),
        [
            "envs",
            "format",
            "generations",
            "locks",
            "private",
            "roots",
            "staging",
            "store"
        ]
        .map(name)
    );
    // D-0060: others pass through to the store and the generations, and
    // nothing else is theirs to enter.
    for (made, bits) in [
        ("store", 0o711),
        ("generations", 0o711),
        ("private", 0o700),
        ("envs", 0o700),
        ("locks", 0o700),
        ("roots", 0o700),
        ("staging", 0o700),
    ] {
        assert_eq!(
            fs.metadata(&dir, &name(made)).unwrap().permissions.bits(),
            bits,
            "{made}"
        );
    }
    let roots = fs.open_dir(&dir, &name("roots")).unwrap();
    assert_eq!(
        fs.read_dir(&roots).unwrap(),
        [name("processes"), name("projects")]
    );

    // `GRIPSACK_HOME` on another disk, reached through a link: the paths
    // an environment's links hold have no link in them.
    fs.create_dir(&root, &name("disk"), Permissions::new(0o755))
        .unwrap();
    fs.symlink(&root, &name("state"), Path::new("/disk/gripsack"))
        .unwrap();
    let state = open_state(&fs, Path::new("/state")).unwrap();
    assert_eq!(state.path(), Path::new("/disk/gripsack"));
    fs.symlink(&root, &name("again"), Path::new("disk/gripsack"))
        .unwrap();
    assert_eq!(
        open_state(&fs, Path::new("/again")).unwrap().path(),
        Path::new("/disk/gripsack")
    );
}

#[test]
fn host_facts_are_the_glibc_and_the_libraries_the_lock_asks_for() {
    let fs = MemFs::new();
    let root = fs.root().unwrap();
    fs.create_dir(&root, &name("usr"), Permissions::new(0o755))
        .unwrap();
    let usr = fs.open_dir(&root, &name("usr")).unwrap();
    fs.create_dir(&usr, &name("lib64"), Permissions::new(0o755))
        .unwrap();
    let lib = fs.open_dir(&usr, &name("lib64")).unwrap();
    fs.symlink(&lib, &name("libz.so.1"), Path::new("libz.so.1.3"))
        .unwrap();
    fs.symlink(&lib, &name("libunused.so.1"), Path::new("libunused.so.1.0"))
        .unwrap();
    // `/lib64` is a link, as on most distributions; `/lib` does not exist.
    fs.symlink(&root, &name("lib64"), Path::new("usr/lib64"))
        .unwrap();
    let host = Host::new([], Some((2, 39)), ["/lib".into(), "/lib64".into()]);

    let m = manifest(MANIFEST);
    let body = archive("tool");
    let needs = "host_libraries = [\"libz.so.1\", \"libgcc_s.so.1\"]\n";
    let lock = read_lock(&[format!(
        "{}{needs}",
        block(&m, "tool", Sha256::of(&body), tree_of("tool", &body))
    )]);
    let facts = host_facts(&fs, &host, &lock);
    assert_eq!(facts.glibc, Some((2, 39)));
    assert_eq!(facts.libraries, ["libz.so.1".to_owned()].into());
    let error = resolve(&m, &lock, None, &facts).unwrap_err();
    assert_eq!(
        error.diagnostics()[0].message,
        "this machine cannot run `tool`: this machine does not have libgcc_s.so.1"
    );
    // The settled lock of the fixture asks nothing of a host.
    assert!(
        host_facts(&MemFs::new(), &Host::default(), &settled(&m))
            .libraries
            .is_empty()
    );
}

// ---- `git:` and `editable:` tools ---------------------------------------------

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

/// A repository with the command `hello`, and a directory of the workspace
/// whose script `hello` is the command `hi`.
const TREES: &str = "[tools]\nrepo = { git = \"https://example.org/o/repo.git\", bin = [\"hello\"] }\nscripts = { editable = \"tools/scripts\", bin = [{ hi = \"hello\" }] }\n";

/// A `git` that makes a checkout where it is started: its own directory and
/// the script `bin/hello` with the text `body`. `failing` exits with 128.
fn git(fs: &Arc<MemFs>, body: &'static [u8], failing: Option<&'static str>) -> MemSpawn {
    let fs = Arc::clone(fs);
    MemSpawn::new().program("git", move |launch| {
        let at = launch.dir.to_str().unwrap();
        let step = launch.args.first().and_then(|step| step.to_str());
        if step == failing {
            return Status {
                code: Some(128),
                stdout: Vec::new(),
                stderr: b"fatal: repository not found\n".to_vec(),
            };
        }
        match step {
            Some("init") => {
                support::world::file(&fs, &format!("{at}/.git/HEAD"), b"ref\n", 0o644);
            }
            Some("checkout") => support::world::file(&fs, &format!("{at}/bin/hello"), body, 0o755),
            _ => {}
        }
        Status {
            code: Some(0),
            stdout: format!("{COMMIT}\tHEAD\n").into_bytes(),
            stderr: Vec::new(),
        }
    })
}

const HELLO: &[u8] = b"#!/bin/sh\necho hello\n";

/// The lock `grip lock` writes for [`TREES`] on a machine of its own, and
/// that machine.
fn locked_trees() -> (support::world::World, String) {
    let mut machine = support::world::World::new(TREES);
    support::world::file(
        &machine.fs,
        "/ws/tools/scripts/hello",
        b"#!/bin/sh\n",
        0o755,
    );
    machine.spawn = git(&machine.fs, HELLO, None);
    machine.lock_with(&MemNet::new()).unwrap();
    let lock = machine.lock().unwrap();
    (machine, lock)
}

/// A machine that prepares: a filesystem a fake `git` can write to, and
/// the state directory at `/state`.
struct Machine {
    fs: Arc<MemFs>,
    spawn: MemSpawn,
    state: State<MemDir>,
    host: Host,
    mirrors: Vec<Rule>,
}

impl Machine {
    fn new(fs: Arc<MemFs>, spawn: MemSpawn) -> Self {
        let state = open_state(&*fs, Path::new("/state")).unwrap();
        Machine {
            fs,
            spawn,
            state,
            host: support::world::host(Some((2, 39))),
            mirrors: Vec::new(),
        }
    }

    /// Prepare the default environment of [`TREES`] from `lock`, for the
    /// workspace at `workspace`.
    fn prepare(&self, lock: &str, workspace: &str) -> Result<Prepared, EnvError> {
        self.prepare_from(TREES, lock, workspace, &MemNet::new())
    }

    /// Prepare the default environment of `text` from `lock`, over `net`.
    fn prepare_from(
        &self,
        text: &str,
        lock: &str,
        workspace: &str,
        net: &MemNet,
    ) -> Result<Prepared, EnvError> {
        let mut m = manifest(text);
        if !gripsack_manifest::snapshot::directories(&m).is_empty() {
            m = directory::observed(&*self.fs, &support::world::dir(&self.fs, workspace), m);
        }
        let lock = read_text(lock);
        let env = resolve(&m, &lock, None, &HostFacts::default()).unwrap();
        let caps = SyncCaps {
            progress: Default::default(),
            fs: &*self.fs,
            net,
            spool: &MemSpool::new(),
            locks: &MemLocks::new(),
            spawn: &self.spawn,
            helper: gripsack_engine::fetch::conda::helper::HelperProcess(&MemSpawn::new()),
            host: &self.host,
            network: &NetSettings::default(),
            state: &self.state,
            workspace: Path::new(workspace),
            downloads: Downloads {
                mirrors: &self.mirrors,
                limits: FetchLimits::default(),
                time: Duration::from_secs(60),
            },
        };
        prepare(&env, &caps)
    }

    /// The names in the directory `path` below the state directory.
    fn names(&self, path: &str) -> Vec<String> {
        let dir = support::world::dir(&self.fs, &format!("/state/{path}"));
        let names = self.fs.read_dir(&dir).unwrap();
        let text =
            |name: gripsack_engine::port::Name| name.as_os_str().to_str().unwrap().to_owned();
        names.into_iter().map(text).collect()
    }

    /// What the link `command` of the prepared environment names.
    fn link(&self, prepared: &Prepared, command: &str) -> PathBuf {
        let bin = support::world::dir(&self.fs, prepared.bin.to_str().unwrap());
        self.fs.read_link(&bin, &name(command)).unwrap()
    }
}

fn read_text(lock: &str) -> gripsack_manifest::lock::Lock {
    let mut sources = gripsack_manifest::diag::Sources::new();
    gripsack_manifest::lock::read(sources.add("gripsack.lock", lock), lock).unwrap()
}

/// The tree the lock names for the tool `repo`.
fn locked_tree(lock: &str) -> Sha256 {
    let lock = read_text(lock);
    Sha256::from_bytes(*lock.tools[0].platform.tree.unwrap().as_bytes())
}

// claim: ENV-11
// What `grip lock` records for a `git:` tool is what `grip sync` makes
// again on a machine that has only the lock (docs/spec/lock.md, `LOCK-9`).
#[test]
fn a_git_tool_is_checked_out_again_as_the_tree_the_lock_names() {
    let (_, lock) = locked_trees();
    let tree = locked_tree(&lock);

    let fs = Arc::new(MemFs::new());
    let second = Machine::new(Arc::clone(&fs), git(&fs, HELLO, None));
    let prepared = second.prepare(&lock, "/ws").unwrap();
    assert_eq!(
        prepared.objects,
        [tree],
        "an `editable:` tool has no object"
    );
    assert_eq!(second.names("store"), [tree.to_string()]);
    assert!(second.names("staging").is_empty());
    // Sealed, and without git's own directory.
    assert_eq!(
        second.names(&format!("store/{tree}")),
        ["bin"],
        "git's directory is not part of the tree"
    );
    assert_eq!(
        second.link(&prepared, "hello"),
        PathBuf::from(format!("/state/store/{tree}/bin/hello"))
    );
    let store = support::world::dir(&fs, &format!("/state/store/{tree}/bin"));
    assert_eq!(
        fs.metadata(&store, &name("hello"))
            .unwrap()
            .permissions
            .bits(),
        0o555
    );

    // The locked commit was fetched, in `staging/`, and the remote's HEAD
    // was not asked: the lock is the answer.
    let launches = second.spawn.launches();
    let steps: Vec<&str> = launches
        .iter()
        .map(|launch| launch.args[0].to_str().unwrap())
        .collect();
    assert_eq!(steps, ["init", "remote", "fetch", "checkout", "rev-parse"]);
    assert_eq!(launches[2].args.last().unwrap(), COMMIT);
    assert!(
        launches
            .iter()
            .all(|launch| launch.dir.starts_with("/state/staging"))
    );

    // With the object in the store `git` is not started and nothing is
    // written, also when the environment's directory has to be made again.
    let effects = fs.effects();
    assert_eq!(second.prepare(&lock, "/ws").unwrap(), prepared);
    assert_eq!(fs.effects(), effects);
    fs.remove_tree(
        &support::world::dir(&fs, "/state/envs"),
        &name(&prepared.digest.to_string()),
    )
    .unwrap();
    assert_eq!(second.prepare(&lock, "/ws").unwrap(), prepared);
    assert_eq!(second.spawn.launches().len(), launches.len());
}

#[test]
fn the_machine_that_locked_a_git_tool_does_not_fetch_it_again() {
    let (machine, lock) = locked_trees();
    let asked = machine.spawn.launches().len();
    let fs = Arc::clone(&machine.fs);
    let first = Machine::new(fs, machine.spawn);
    let prepared = first.prepare(&lock, "/ws").unwrap();
    assert_eq!(prepared.objects, [locked_tree(&lock)]);
    assert_eq!(first.spawn.launches().len(), asked);
}

#[test]
fn a_checkout_that_is_not_the_locked_tree_is_refused_and_nothing_is_prepared() {
    let (_, lock) = locked_trees();
    let fs = Arc::new(MemFs::new());
    // The commit's name is the same and its content is not.
    let second = Machine::new(Arc::clone(&fs), git(&fs, b"#!/bin/sh\necho other\n", None));
    let error = second.prepare(&lock, "/ws").unwrap_err();
    assert_eq!(error.code(), Some("E0302"), "{error}");
    assert!(
        error.to_string().starts_with("`repo` was not fetched: "),
        "{error}"
    );
    for directory in ["store", "staging", "envs"] {
        assert!(second.names(directory).is_empty(), "{directory}");
    }
}

#[test]
fn a_git_that_fails_or_is_missing_is_reported_and_leaves_nothing_staged() {
    let (_, lock) = locked_trees();
    let fs = Arc::new(MemFs::new());
    let second = Machine::new(Arc::clone(&fs), git(&fs, HELLO, Some("fetch")));
    let error = second.prepare(&lock, "/ws").unwrap_err();
    assert_eq!(error.code(), Some("E0305"), "{error}");
    assert_eq!(
        error.to_string(),
        "`repo` was not fetched from `https://example.org/o/repo.git`: git fetch failed with status 128: fatal: repository not found"
    );
    for directory in ["store", "staging", "envs"] {
        assert!(second.names(directory).is_empty(), "{directory}");
    }

    // No `git` on the machine.
    let none = Machine::new(Arc::new(MemFs::new()), MemSpawn::new());
    let error = none.prepare(&lock, "/ws").unwrap_err();
    assert!(matches!(error, EnvError::Git { .. }), "{error}");
    assert!(none.names("staging").is_empty());
}

// claim: ENV-12
// An `editable:` tool exposes the commands `bin` names, from the workspace: no
// object, and a directory under `envs/` that is this workspace's alone.
#[test]
fn an_editable_tool_links_its_commands_into_the_workspace() {
    let (machine, lock) = locked_trees();
    let fs = Arc::clone(&machine.fs);
    let first = Machine::new(fs, machine.spawn);
    let prepared = first.prepare(&lock, "/ws").unwrap();
    assert_eq!(
        first.names(&format!("envs/{}/bin", prepared.digest)),
        ["hello", "hi"]
    );
    assert_eq!(
        first.link(&prepared, "hi"),
        PathBuf::from("/ws/tools/scripts/hello")
    );
    // Nothing of the workspace is copied into the store.
    assert_eq!(first.names("store"), [locked_tree(&lock).to_string()]);

    // The same file and lock in another workspace is another directory:
    // the first one's links are not shared and not edited.
    let other = first.prepare(&lock, "/elsewhere/ws").unwrap();
    assert_ne!(other.digest, prepared.digest);
    assert_eq!(
        first.link(&other, "hi"),
        PathBuf::from("/elsewhere/ws/tools/scripts/hello")
    );
    assert_eq!(
        first.link(&prepared, "hi"),
        PathBuf::from("/ws/tools/scripts/hello")
    );
    assert_eq!(first.names("envs").len(), 2);
    // The store object is shared.
    assert_eq!(other.objects, prepared.objects);
}

/// The machine's mirror for the hosts of the tests: `example.org` from
/// inside the network.
fn mirror() -> Vec<Rule> {
    vec![Rule {
        from: b"https://example.org/".to_vec(),
        to: b"https://mirror.corp.example/org/".to_vec(),
    }]
}

const VIA: &str = "asked through the mirror rule `\"https://example.org/\" = \"https://mirror.corp.example/org/\"`";

// A locked download is asked from the mirror the machine's rule names, and
// from nowhere else; the lock's digests decide as without a mirror.
#[test]
fn a_download_is_fetched_through_the_machines_mirror() {
    let mut world = World::new();
    world.mirrors = mirror();
    world.net = MemNet::new()
        .serve(
            "https://mirror.corp.example/org/dist/tool.tar",
            archive("tool"),
        )
        .serve(
            "https://mirror.corp.example/org/dist/gcc.tar",
            archive("gcc"),
        );
    let direct = World::new();
    let cpp = resolved(Some("cpp"));
    let through = prepare(&cpp, &world.sync_caps()).unwrap();
    assert_eq!(through, prepare(&cpp, &direct.sync_caps()).unwrap());
    assert_eq!(
        sorted(world.net.requests()),
        [
            "https://mirror.corp.example/org/dist/gcc.tar",
            "https://mirror.corp.example/org/dist/tool.tar"
        ]
    );
    assert_eq!(world.names("store"), direct.names("store"));

    // The mirror serves other bytes: refused with the rule named, and
    // nothing is unpacked or published.
    let mut other = World::new();
    other.mirrors = mirror();
    other.net = MemNet::new().serve(
        "https://mirror.corp.example/org/dist/tool.tar",
        archive("gcc"),
    );
    let error = prepare(&resolved(None), &other.sync_caps()).unwrap_err();
    assert_eq!(error.code(), Some("E0301"), "{error}");
    assert!(
        error
            .to_string()
            .contains("https://mirror.corp.example/org/dist/tool.tar"),
        "{error}"
    );
    assert!(error.to_string().ends_with(VIA), "{error}");
    for directory in ["store", "staging", "envs"] {
        assert!(other.names(directory).is_empty(), "{directory}");
    }

    // The mirror does not answer: `E0305` with the rule, and no fallback
    // to upstream.
    let mut silent = World::new();
    silent.mirrors = mirror();
    silent.net = MemNet::new().serve(&url("tool"), archive("tool"));
    let error = prepare(&resolved(None), &silent.sync_caps()).unwrap_err();
    assert_eq!(error.code(), Some("E0305"), "{error}");
    assert!(error.to_string().contains(VIA), "{error}");
    assert_eq!(
        silent.net.requests(),
        ["https://mirror.corp.example/org/dist/tool.tar"]
    );
}

#[test]
fn a_git_tool_is_checked_out_through_the_machines_mirror() {
    let (_, lock) = locked_trees();
    let tree = locked_tree(&lock);
    let fs = Arc::new(MemFs::new());
    let mut second = Machine::new(Arc::clone(&fs), git(&fs, HELLO, None));
    second.mirrors = mirror();
    let prepared = second.prepare(&lock, "/ws").unwrap();
    assert_eq!(prepared.objects, [tree]);
    // The remote `git` fetches from is the mirror's.
    let urls: Vec<String> = second
        .spawn
        .launches()
        .iter()
        .flat_map(|launch| launch.args.iter())
        .filter_map(|arg| arg.to_str())
        .filter(|arg| arg.starts_with("https://"))
        .map(str::to_owned)
        .collect();
    assert_eq!(urls, ["https://mirror.corp.example/org/o/repo.git"]);

    // Another tree behind the mirror: `E0302`, with the rule.
    let fs = Arc::new(MemFs::new());
    let mut other = Machine::new(Arc::clone(&fs), git(&fs, b"#!/bin/sh\necho other\n", None));
    other.mirrors = mirror();
    let error = other.prepare(&lock, "/ws").unwrap_err();
    assert_eq!(error.code(), Some("E0302"), "{error}");
    assert!(error.to_string().ends_with(VIA), "{error}");
    assert!(other.names("store").is_empty());

    // `git` fails behind the mirror: `E0305`, with the rule.
    let fs = Arc::new(MemFs::new());
    let mut failing = Machine::new(Arc::clone(&fs), git(&fs, HELLO, Some("fetch")));
    failing.mirrors = mirror();
    let error = failing.prepare(&lock, "/ws").unwrap_err();
    assert_eq!(error.code(), Some("E0305"), "{error}");
    assert!(
        error.to_string().starts_with(&format!(
            "`repo` was not fetched from `https://example.org/o/repo.git`, {VIA}: "
        )),
        "{error}"
    );
}

// A working tree exposes only what `bin` names: a `git:` tool with
// programs in `bin/` and no `bin` has no command (docs/spec/lock.md,
// "Which sources infer").
#[test]
fn a_git_tool_without_bin_exposes_nothing() {
    const BARE: &str = "[tools]\nrepo = { git = \"https://example.org/o/repo.git\" }\n";
    let mut machine = support::world::World::new(BARE);
    machine.spawn = git(&machine.fs, HELLO, None);
    let outcome = machine.lock_with(&MemNet::new()).unwrap();
    assert!(outcome.resolved[0].commands.is_empty());
    let lock = machine.lock().unwrap();
    assert!(lock.contains("bin = {}"), "{lock}");
    let tree = locked_tree(&lock);
    let first = Machine::new(Arc::clone(&machine.fs), machine.spawn);
    let prepared = first
        .prepare_from(BARE, &lock, "/ws", &MemNet::new())
        .unwrap();
    assert_eq!(prepared.objects, [tree]);
    // The program is in the tree and is no command.
    assert_eq!(first.names(&format!("store/{tree}/bin")), ["hello"]);
    assert!(
        first
            .names(&format!("envs/{}/bin", prepared.digest))
            .is_empty()
    );
}

// A bare download is the tree of one file named by the last segment of its
// URL, so the link of its command resolves to a path with that name, on
// the machine that locked it and on one that has only the lock
// (docs/spec/store.md, "One file is a tree of one entry").
#[test]
fn the_link_of_a_bare_download_ends_in_the_last_segment_of_its_url() {
    let url = "https://example.org/dl/tool-1.2.0-linux-amd64?download=1";
    let text = format!("[tools]\ntool = \"url:{url}\"\n");
    let net = || MemNet::new().serve(url, HELLO);
    let locking = support::world::World::new(&text);
    locking.lock_with(&net()).unwrap();
    let lock = locking.lock().unwrap();
    let tree = locked_tree(&lock);
    for fs in [Arc::clone(&locking.fs), Arc::new(MemFs::new())] {
        let machine = Machine::new(fs, MemSpawn::new());
        let prepared = machine.prepare_from(&text, &lock, "/ws", &net()).unwrap();
        assert_eq!(
            machine.link(&prepared, "tool"),
            PathBuf::from(format!("/state/store/{tree}/tool-1.2.0-linux-amd64"))
        );
    }
}

// claim: ENV-24
// A `path:` tool runs from the store: the directory is its source on a
// machine that has only the lock and the workspace.
#[test]
fn a_path_tool_is_taken_from_the_workspace_as_the_tree_the_lock_names() {
    const TAKEN: &str =
        "[tools]\nscripts = { path = \"tools/scripts\", bin = [{ hi = \"hello\" }] }\n";
    let machine = support::world::World::new(TAKEN);
    let script = "/ws/tools/scripts/hello";
    support::world::file(&machine.fs, script, HELLO, 0o755);
    machine.lock_with(&MemNet::new()).unwrap();
    let lock = machine.lock().unwrap();
    let tree = locked_tree(&lock);

    let fs = Arc::new(MemFs::new());
    support::world::file(&fs, script, HELLO, 0o755);
    let second = Machine::new(Arc::clone(&fs), MemSpawn::new());
    let run = |workspace| second.prepare_from(TAKEN, &lock, workspace, &MemNet::new());
    let prepared = run("/ws").unwrap();
    assert_eq!(prepared.objects, [tree]);
    assert_eq!(second.names("store"), [tree.to_string()]);
    assert!(second.names("staging").is_empty());
    let program = second.link(&prepared, "hi");
    assert!(program.ends_with(format!("{tree}/hello")), "{program:?}");

    // The same directory in another workspace is the same environment.
    support::world::file(&fs, "/elsewhere/ws/tools/scripts/hello", HELLO, 0o755);
    let other = run("/elsewhere/ws").unwrap();
    assert_eq!(other.digest, prepared.digest);
    assert_eq!(second.names("envs").len(), 1);
}
