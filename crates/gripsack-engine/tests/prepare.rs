//! Spec: docs/spec/env.md
//!
//! `prepare` and `sync` against the fakes: what reaches the store and
//! `envs/DIGEST`, what a second run costs, and what a refusal leaves.

mod support;

use gripsack_engine::env::{self, EnvError, STORE_LOCK, host_facts, open_state, prepare};
use gripsack_engine::port::{Errno, Fs, FsRead, Host, Locks, MemFs, ObjectKind, Permissions};
use gripsack_engine::store::Sha256;
use gripsack_manifest::names::EnvName;
use gripsack_manifest::resolve::{HostFacts, resolve};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use support::env::{
    MANIFEST, STATE, World, archive, block, manifest, read_lock, resolved, settled, tree_of, url,
};
use support::name;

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
    assert_eq!(world.net.requests(), [url("gcc"), url("tool")]);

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
fn a_tool_this_build_cannot_fetch_is_refused_before_any_request() {
    let world = World::new();
    let text = format!("{MANIFEST}\n[environments.py.tools]\npython = \"conda:python\"\n");
    let m = manifest(&text);
    let python = m
        .tool(&gripsack_manifest::names::ToolName::new("python").unwrap())
        .unwrap();
    let spec = gripsack_manifest::spec::digest(&python.value, m.defaults());
    let conda = format!(
        r#"
[[tool]]
name = "python"
source = "conda:python"
spec = "{spec}"
version = "3.13.1"
channels = ["conda-forge"]

[tool.linux-x86_64]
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
    let error = prepare(&env, &world.sync_caps()).unwrap_err();
    assert!(
        matches!(&error, EnvError::NotBuilt { tool, .. } if tool == "python"),
        "{error}"
    );
    assert_eq!(error.code(), None);
    assert!(world.net.requests().is_empty());
    assert!(world.names("store").is_empty());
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
        ["envs", "roots", "staging", "store"].map(name)
    );
    for private in ["envs", "roots", "staging"] {
        assert_eq!(
            fs.metadata(&dir, &name(private))
                .unwrap()
                .permissions
                .bits(),
            0o700
        );
    }
    let roots = fs.open_dir(&dir, &name("roots")).unwrap();
    assert_eq!(fs.read_dir(&roots).unwrap(), [name("processes")]);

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
