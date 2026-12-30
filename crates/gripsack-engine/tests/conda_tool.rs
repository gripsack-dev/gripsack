//! Spec: docs/spec/store.md
//!
//! A `conda:` tool end to end over the fakes: `grip lock` solves it through
//! a helper that answers with protocol frames and writes the archives it is
//! asked for into the `MemFs`, the packages become Package objects, the
//! prefix is built from them, and preparing the environment links its
//! commands into the prefix.

mod support;

use gripsack_engine::env::{Downloads, SyncCaps, open_state, prepare};
use gripsack_engine::fetch::conda::helper::HelperProcess;
use gripsack_engine::fetch::conda::prefix::{RECORD, prefix_digest};
use gripsack_engine::fetch::conda::protocol::{self, Request};
use gripsack_engine::fetch::limits::FetchLimits;
use gripsack_engine::port::{
    FsRead, MemDir, MemFs, MemLocks, MemNet, MemSpawn, MemSpool, Name, NetSettings, ObjectId,
};
use gripsack_engine::store::Sha256;
use gripsack_kernel::mirror::Rule;
use gripsack_manifest::diag::{Code, FetchCode, FileId, LockCode, Sources};
use gripsack_manifest::lock;
use gripsack_manifest::resolve::{HostFacts, resolve};
use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use support::world::{self, FORGE, HELPER, STATE, Served, World, codes, conda_helper, host};
use support::{Item, tarball};

/// The build prefix of the packages below: longer than any prefix of the
/// store, as conda-build's is.
const PLACEHOLDER: &str = "/home/conda/feedstock_root/build_artifacts/hello_1700000000000/_h_env_placehold_placehold_placehold_placehold_placehold";

fn bz2(items: &[Item]) -> Vec<u8> {
    let mut encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    encoder.write_all(&tarball(items)).unwrap();
    encoder.finish().unwrap()
}

fn leak(text: String) -> &'static str {
    text.leak()
}

/// `hello`: a script that names its prefix, a binary file with the
/// placeholder in a C string, an activation script, and a file of its own.
fn hello() -> Served {
    let script = leak(format!(
        "#!/bin/sh\ncat {PLACEHOLDER}/share/greet/msg.txt\n"
    ));
    let binary = leak(format!("\x7fELF\0{PLACEHOLDER}/lib\0tail"));
    let paths = leak(format!(
        r#"{{"paths_version": 1, "paths": [
            {{"_path": "bin/hello", "path_type": "hardlink", "prefix_placeholder": "{PLACEHOLDER}", "file_mode": "text"}},
            {{"_path": "lib/libhello.so", "path_type": "hardlink", "prefix_placeholder": "{PLACEHOLDER}", "file_mode": "binary"}},
            {{"_path": "share/hello/README", "path_type": "hardlink"}}
        ]}}"#
    ));
    Served::new(
        "hello",
        "1.2",
        "hello-1.2-h0_0.tar.bz2",
        bz2(&[
            Item::File("bin/hello", script.as_bytes(), 0o755),
            Item::File("bin/.hello-post-link.sh", b"exit 0\n", 0o755),
            Item::File("lib/libhello.so", binary.as_bytes(), 0o755),
            Item::File("share/hello/README", b"hello\n", 0o644),
            Item::File("etc/conda/activate.d/hello.sh", b"export HELLO=1\n", 0o644),
            Item::File("info/index.json", b"{\"name\": \"hello\"}", 0o644),
            Item::File("info/paths.json", paths.as_bytes(), 0o644),
        ]),
    )
}

/// `bye`: another tool that needs `libgreet`.
fn bye() -> Served {
    Served::new(
        "bye",
        "3",
        "bye-3-h0_0.tar.bz2",
        bz2(&[
            Item::File("bin/bye", b"#!/bin/sh\necho bye\n", 0o755),
            Item::File("info/index.json", b"{\"name\": \"bye\"}", 0o644),
        ]),
    )
}

/// The package both tools solve with.
fn libgreet() -> Served {
    Served::new(
        "libgreet",
        "0.1",
        "libgreet-0.1-h0_0.tar.bz2",
        bz2(&[
            Item::File("share/greet/msg.txt", b"greetings\n", 0o644),
            Item::Link("share/greet/latest.txt", "msg.txt"),
            Item::File("info/index.json", b"{\"name\": \"libgreet\"}", 0o644),
        ]),
    )
}

/// What `path` below the state directory is, and its bytes for a file.
fn at(fs: &MemFs, path: &str) -> MemDir {
    let mut dir = fs.root().unwrap();
    for part in format!("{STATE}/{path}")
        .split('/')
        .filter(|p| !p.is_empty())
    {
        dir = fs.open_dir(&dir, &Name::new(part).unwrap()).unwrap();
    }
    dir
}

fn split(path: &str) -> (&str, Name) {
    let (parent, leaf) = path.rsplit_once('/').unwrap();
    (parent, Name::new(leaf).unwrap())
}

fn read(fs: &MemFs, path: &str) -> Vec<u8> {
    let (parent, leaf) = split(path);
    fs.read(&at(fs, parent), &leaf).unwrap()
}

fn inode(fs: &MemFs, path: &str) -> ObjectId {
    let (parent, leaf) = split(path);
    fs.metadata(&at(fs, parent), &leaf).unwrap().object
}

fn exists(fs: &MemFs, path: &str) -> bool {
    let (parent, leaf) = split(path);
    let mut dir = fs.root().unwrap();
    for part in format!("{STATE}/{parent}")
        .split('/')
        .filter(|p| !p.is_empty())
    {
        match fs.open_dir(&dir, &Name::new(part).unwrap()) {
            Ok(next) => dir = next,
            Err(_) => return false,
        }
    }
    fs.metadata(&dir, &leaf).is_ok()
}

fn sha(served: &Served) -> Sha256 {
    Sha256::of(&served.body)
}

fn prefix_of(packages: &[&Served]) -> Sha256 {
    let digests: Vec<Sha256> = packages.iter().map(|served| sha(served)).collect();
    prefix_digest(digests.iter())
}

const HELLO: &str = "[defaults]\nglibc = \"2.28\"\n\n[tools]\nhello = \"conda:hello@1.2\"\n";

#[test]
fn a_conda_tool_is_solved_through_the_helper_and_locked_with_its_packages() {
    let mut world = World::new(HELLO);
    world.helper = conda_helper(&world.fs, vec![hello(), libgreet()]);
    world.mirrors = vec![Rule {
        from: b"https://conda.anaconda.org/".to_vec(),
        to: b"https://mirror.corp.example/conda/".to_vec(),
    }];
    let outcome = world.lock_with(&MemNet::new()).unwrap();
    let text = world.lock().unwrap();
    let locked = lock::read(FileId(0), &text).unwrap();
    let tool = &locked.tools[0];
    assert_eq!(tool.version, "1.2");
    assert_eq!(tool.platform.glibc.unwrap().to_string(), "2.28");
    assert_eq!(
        tool.platform
            .bin
            .keys()
            .map(|name| name.as_str())
            .collect::<Vec<_>>(),
        ["hello"],
        "a hidden script of `bin/` is not a command"
    );
    // Upstream's URLs, composed from the declared channel, never the mirror.
    let urls: Vec<&str> = tool
        .platform
        .packages
        .iter()
        .map(|p| p.url.as_str())
        .collect();
    assert_eq!(
        urls,
        [
            format!("{FORGE}/linux-64/hello-1.2-h0_0.tar.bz2"),
            format!("{FORGE}/linux-64/libgreet-0.1-h0_0.tar.bz2"),
        ]
    );
    assert!(!text.contains("mirror.corp.example"));
    // One solve and one download, both through the mirror; the solve is
    // for the stated glibc.
    let launches = world.helper.launches();
    assert_eq!(launches.len(), 2);
    let Request::Solve(solve) = protocol::decode_request(&launches[0].input).unwrap() else {
        panic!("not a solve");
    };
    assert_eq!(
        solve.channels,
        ["https://mirror.corp.example/conda/conda-forge"]
    );
    assert_eq!(solve.specs, ["hello =1.2"]);
    assert!(
        solve
            .virtual_packages
            .iter()
            .any(|p| p.name == "__glibc" && p.version.as_str() == "2.28")
    );
    let Request::Download(download) = protocol::decode_request(&launches[1].input).unwrap() else {
        panic!("not a download");
    };
    assert!(
        download
            .archives
            .iter()
            .all(|a| a.url.starts_with("https://mirror.corp.example/"))
    );
    assert_eq!(launches[1].program, HELPER);

    // W0308 names the package and its scripts, once.
    let warnings: Vec<_> = outcome
        .resolved
        .iter()
        .flat_map(|line| &line.warnings)
        .collect();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].code, Code::Fetch(FetchCode::CondaScripts));
    assert!(warnings[0].message.contains("`hello`"));
    assert_eq!(
        warnings[0].notes,
        ["`hello`: `bin/.hello-post-link.sh`, `etc/conda/activate.d/hello.sh`"]
    );
    assert_eq!(outcome.resolved[0].detail, "conda-forge, 2 packages");

    // Locking again asks nothing and says nothing.
    let again = world.lock_with(&MemNet::new()).unwrap();
    assert!(again.resolved.is_empty());
    assert_eq!(world.helper.launches().len(), 2);
}

#[test]
fn the_prefix_is_built_from_the_packages_and_rewritten_for_its_path() {
    for admitted in [false, true] {
        check_relocated_prefix(admitted);
    }
}

fn check_relocated_prefix(admitted: bool) {
    let mut world = World::new(HELLO);
    world.fs.model_prefix_admission(admitted);
    world.helper = conda_helper(&world.fs, vec![hello(), libgreet()]);
    world.lock_with(&MemNet::new()).unwrap();
    let prefix = prefix_of(&[&hello(), &libgreet()]);
    let root = format!("store/{prefix}");
    let path = format!("{STATE}/store/{prefix}");
    // A file with the placeholder is a copy that names the prefix.
    let script = String::from_utf8(read(&world.fs, &format!("{root}/bin/hello"))).unwrap();
    assert_eq!(
        script,
        format!("#!/bin/sh\ncat {path}/share/greet/msg.txt\n")
    );
    let binary = read(&world.fs, &format!("{root}/lib/libhello.so"));
    let original = format!("\x7fELF\0{PLACEHOLDER}/lib\0tail").into_bytes();
    assert_eq!(
        binary.len(),
        original.len(),
        "a binary file keeps its length"
    );
    assert!(binary.starts_with(format!("\x7fELF\0{path}/lib\0\0").as_bytes()));
    assert!(binary.ends_with(b"\0tail"));
    assert_ne!(
        inode(&world.fs, &format!("{root}/bin/hello")),
        inode(&world.fs, &format!("store/{}/bin/hello", sha(&hello())))
    );
    // Every other file is the package's own.
    for (file, package) in [
        ("share/greet/msg.txt", sha(&libgreet())),
        ("share/hello/README", sha(&hello())),
    ] {
        assert_eq!(
            inode(&world.fs, &format!("{root}/{file}")),
            inode(&world.fs, &format!("store/{package}/{file}")),
            "{file}"
        );
    }
    // Links stay links, `info/` stays in the package, scripts stay files.
    let latest = format!("{root}/share/greet/latest.txt");
    let (dir, leaf) = split(&latest);
    assert_eq!(
        world.fs.read_link(&at(&world.fs, dir), &leaf).unwrap(),
        Path::new("msg.txt")
    );
    assert!(!exists(&world.fs, &format!("{root}/info/index.json")));
    assert!(exists(
        &world.fs,
        &format!("{root}/etc/conda/activate.d/hello.sh")
    ));
    // The prefix records each package with its tree.
    let record = String::from_utf8(read(&world.fs, &format!("{root}/{RECORD}"))).unwrap();
    let lines: Vec<&str> = record.lines().collect();
    assert_eq!(lines.len(), 2);
    for served in [hello(), libgreet()] {
        let package = at(&world.fs, &format!("store/{}", sha(&served)));
        let tree = gripsack_engine::store::tree::digest(&*world.fs, &package).unwrap();
        assert!(lines.contains(&format!("{} {tree}", sha(&served)).as_str()));
    }
    let mode = world
        .fs
        .metadata(
            &at(&world.fs, "store"),
            &Name::new(prefix.to_string()).unwrap(),
        )
        .unwrap()
        .permissions
        .bits();
    assert_eq!(mode, 0o555);
}

// claim: STORE-9
#[test]
fn two_tools_that_share_a_package_store_its_files_once() {
    let mut world = World::new(HELLO);
    world.helper = conda_helper(&world.fs, vec![hello(), libgreet()]);
    world.lock_with(&MemNet::new()).unwrap();
    world.manifest(&format!("{HELLO}bye = \"conda:bye\"\n"));
    world.helper = conda_helper(&world.fs, vec![bye(), libgreet()]);
    world.lock_with(&MemNet::new()).unwrap();
    // `libgreet` was in the store: only `bye` was downloaded.
    let launches = world.helper.launches();
    let Request::Download(download) = protocol::decode_request(&launches[1].input).unwrap() else {
        panic!("not a download");
    };
    assert_eq!(download.archives.len(), 1);
    assert!(download.archives[0].url.ends_with("/bye-3-h0_0.tar.bz2"));
    let first = prefix_of(&[&hello(), &libgreet()]);
    let second = prefix_of(&[&bye(), &libgreet()]);
    assert_ne!(first, second);
    let shared = "share/greet/msg.txt";
    assert_eq!(
        inode(&world.fs, &format!("store/{first}/{shared}")),
        inode(&world.fs, &format!("store/{second}/{shared}"))
    );
    assert_eq!(
        inode(&world.fs, &format!("store/{second}/{shared}")),
        inode(&world.fs, &format!("store/{}/{shared}", sha(&libgreet())))
    );
}

fn sync_caps<'a>(
    fs: &'a MemFs,
    state: &'a gripsack_engine::env::State<MemDir>,
    helper: &'a MemSpawn,
    host: &'a gripsack_engine::port::Host,
    spawn: &'a MemSpawn,
) -> SyncCaps<'a, MemFs, MemNet, MemSpool, MemLocks, MemSpawn> {
    SyncCaps {
        progress: Default::default(),
        fs,
        net: Box::leak(Box::new(MemNet::new())),
        spool: Box::leak(Box::new(MemSpool::new())),
        locks: Box::leak(Box::new(MemLocks::new())),
        spawn,
        helper: HelperProcess(helper),
        host,
        network: Box::leak(Box::new(NetSettings::default())),
        state,
        workspace: Path::new(world::WORKSPACE),
        downloads: Downloads {
            mirrors: &[],
            limits: FetchLimits::default(),
            time: Duration::from_secs(60),
        },
    }
}

#[test]
fn an_environment_links_the_commands_into_the_prefix_and_needs_no_helper_once_it_is_built() {
    let mut world = World::new(HELLO);
    world.helper = conda_helper(&world.fs, vec![hello(), libgreet()]);
    world.lock_with(&MemNet::new()).unwrap();
    let text = world.lock().unwrap();
    let locked = lock::read(FileId(0), &text).unwrap();
    let manifest =
        gripsack_manifest::read(Sources::new().add("gripsack.toml", HELLO), HELLO).unwrap();
    let facts = HostFacts {
        glibc: Some((2, 28)),
        ..HostFacts::default()
    };
    let env = resolve(&manifest, &locked, None, &facts).unwrap();
    let prefix = prefix_of(&[&hello(), &libgreet()]);

    // On another machine with an empty store, the packages are downloaded
    // and the prefix is built again, the same.
    let other = Arc::new(MemFs::new());
    let helper = conda_helper(&other, vec![hello(), libgreet()]);
    let state = open_state(&*other, Path::new(STATE)).unwrap();
    let machine = host(Some((2, 28)));
    let spawn = MemSpawn::new();
    let prepared = prepare(&env, &sync_caps(&other, &state, &helper, &machine, &spawn)).unwrap();
    assert_eq!(helper.launches().len(), 1, "one download, no solve");
    assert!(prepared.objects.contains(&prefix));
    assert!(prepared.objects.contains(&sha(&libgreet())));
    let link = other
        .read_link(
            &at(&other, &format!("envs/{}/bin", prepared.digest)),
            &Name::new("hello").unwrap(),
        )
        .unwrap();
    assert_eq!(
        link,
        Path::new(&format!("{STATE}/store/{prefix}/bin/hello"))
    );

    // With the prefix in the store, nothing is downloaded and no helper is
    // looked for: a helper that does not exist is never started.
    let none = MemSpawn::new();
    let again = prepare(&env, &sync_caps(&other, &state, &none, &machine, &spawn)).unwrap();
    assert_eq!(again.digest, prepared.digest);
    assert!(none.launches().is_empty());
}

#[test]
fn a_helper_that_cannot_be_started_or_found_is_e0307_and_nothing_is_written() {
    let world = World::new(HELLO);
    let report = world.lock_with(&MemNet::new()).unwrap_err();
    assert_eq!(codes(&report), [Code::Fetch(FetchCode::CondaHelper)]);
    assert_eq!(world.lock(), None);
    // Without `GRIPSACK_CONDA_HELPER`, the pinned helper is fetched from
    // the release; a release that does not answer is E0307 too.
    let bare = gripsack_engine::port::Host::new(
        [("HOME", "/home/u"), ("GRIPSACK_HOME", STATE)].map(|(n, v)| (n.into(), v.into())),
        Some((2, 39)),
        [],
    );
    let report = world
        .ensure(
            &MemNet::new(),
            &bare,
            &gripsack_engine::lock::driver::Request::Complete,
            gripsack_engine::lock::driver::Mode::Write,
        )
        .unwrap_err();
    assert_eq!(codes(&report), [Code::Fetch(FetchCode::CondaHelper)]);
    assert!(
        report.diagnostics()[0]
            .message
            .contains("releases/download/core-v")
    );
}

#[test]
fn a_stated_bin_is_found_in_the_prefix_and_one_it_lacks_is_e0214() {
    let mut world = World::new(
        "[defaults]\nglibc = \"2.28\"\n\n[tools]\nhello = { conda = \"hello\", bin = [\"hello\", { greet = \"share/greet/msg.txt\" }] }\n",
    );
    world.helper = conda_helper(&world.fs, vec![hello(), libgreet()]);
    world.lock_with(&MemNet::new()).unwrap();
    let locked = lock::read(FileId(0), &world.lock().unwrap()).unwrap();
    let bin: Vec<String> = locked.tools[0]
        .platform
        .bin
        .iter()
        .map(|(name, path)| format!("{name}={path}"))
        .collect();
    assert_eq!(bin, ["greet=share/greet/msg.txt", "hello=bin/hello"]);

    let mut world = World::new(
        "[defaults]\nglibc = \"2.28\"\n\n[tools]\nhello = { conda = \"hello\", bin = [\"nope\"] }\n",
    );
    world.helper = conda_helper(&world.fs, vec![hello(), libgreet()]);
    let report = world.lock_with(&MemNet::new()).unwrap_err();
    assert_eq!(codes(&report), [Code::Lock(LockCode::BinNotInTree)]);
}
