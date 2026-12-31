//! Spec: docs/spec/env.md
//!
//! What the environment tests share: a workspace file, a hand-written lock
//! for it whose tools are archives a `MemNet` serves, the state directory on
//! a `MemFs`, and the capabilities of `sync` and `run` over the fakes.

use super::{Item, fetch_in, home, tarball};
use gripsack_engine::env::{Downloads, LaunchCaps, State, SyncCaps, open_state};
use gripsack_engine::fetch::conda::helper::HelperProcess;
use gripsack_engine::fetch::limits::FetchLimits;
use gripsack_engine::port::{
    FsRead, Host, MemDir, MemFs, MemLocks, MemNet, MemSpawn, MemSpool, Name, NetSettings, Status,
};
use gripsack_engine::store::Sha256;
use gripsack_kernel::mirror::Rule;
use gripsack_manifest::diag::Sources;
use gripsack_manifest::lock::{self, Lock};
use gripsack_manifest::model::Manifest;
use gripsack_manifest::names::EnvName;
use gripsack_manifest::resolve::{HostFacts, ResolvedEnv, resolve};
use gripsack_manifest::spec;
use std::path::Path;
use std::time::Duration;

/// A project: `tool` for every environment, `gcc` for `cpp`.
pub const MANIFEST: &str = r#"
[tools]
tool = "url:https://example.org/dist/tool.tar"

[env]
EDITOR = "nvim"
CACHE = "~/.cache/tools"

[environments.cpp.tools]
gcc = "url:https://example.org/dist/gcc.tar"

[environments.cpp.env]
EDITOR = "hx"
CC = "gcc"
"#;

/// Where the state directory is on the fake filesystem.
pub const STATE: &str = "/home/u/.local/share/gripsack";

/// Where the workspace is on the fake filesystem.
pub const WORKSPACE: &str = "/home/u/api";

pub fn url(name: &str) -> String {
    format!("https://example.org/dist/{name}.tar")
}

/// The archive of the tool `name`: one command of that name and a file.
pub fn archive(name: &'static str) -> Vec<u8> {
    let path: &'static str = Box::leak(format!("bin/{name}").into_boxed_str());
    tarball(&[
        Item::File(path, b"#!/bin/sh\necho 1.0\n", 0o755),
        Item::File("README", name.as_bytes(), 0o644),
    ])
}

/// The tree digest `body` unpacks to, from a store of its own.
pub fn tree_of(name: &str, body: &[u8]) -> Sha256 {
    let fs = MemFs::new();
    let home = home(&fs).unwrap();
    let net = MemNet::new().serve(&url(name), body);
    let request = gripsack_engine::fetch::download::Fetch::direct(url(name), Sha256::of(body));
    fetch_in(&fs, &net, &home, &request, None).unwrap()
}

pub fn manifest(text: &str) -> Manifest {
    let mut sources = Sources::new();
    gripsack_manifest::read(sources.add("gripsack.toml", text), text).unwrap()
}

/// The block `grip lock` writes for the download `name` of `m`.
pub fn block(m: &Manifest, name: &str, sha256: Sha256, tree: Sha256) -> String {
    let spec = spec_of(m, name);
    let url = url(name);
    format!(
        r#"
[[pin]]
name = "{name}"
source = "url:{url}"
spec = "{spec}"

[pin.linux-x86_64]
inferred = ["strip", "bin", "abi"]
trust_grade = "mirror_tofu"
url = "{url}"
sha256 = "{sha256}"
tree = "{tree}"
strip = 0
bin = {{ {name} = "bin/{name}" }}
"#
    )
}

pub fn read_lock(blocks: &[String]) -> Lock {
    let text = format!("version = 2\n{}", blocks.concat());
    let mut sources = Sources::new();
    lock::read(sources.add("gripsack.lock", text.as_str()), &text).unwrap()
}

/// The lock of [`MANIFEST`]: both tools, as their archives are.
pub fn settled(m: &Manifest) -> Lock {
    let blocks: Vec<String> = ["gcc", "tool"]
        .into_iter()
        .map(|name| {
            let body = archive(name);
            block(m, name, Sha256::of(&body), tree_of(name, &body))
        })
        .collect();
    read_lock(&blocks)
}

pub fn resolved(env: Option<&str>) -> ResolvedEnv {
    let m = manifest(MANIFEST);
    let env = env.map(|name| EnvName::new(name).unwrap());
    resolve(&m, &settled(&m), env.as_ref(), &HostFacts::default()).unwrap()
}

/// Every fake of one test: a network that serves both archives, a shell and
/// the tools as programs, and the state directory, opened.
pub struct World {
    pub fs: MemFs,
    pub net: MemNet,
    pub spool: MemSpool,
    /// `locks/`.
    pub locks: MemLocks,
    /// `roots/processes/`.
    pub roots: MemLocks,
    pub spawn: MemSpawn,
    /// What starts the Conda helper.
    pub helper: MemSpawn,
    /// The machine `git` is started on.
    pub host: Host,
    pub network: NetSettings,
    pub state: State<MemDir>,
    /// The machine's download mirrors.
    pub mirrors: Vec<Rule>,
}

impl World {
    pub fn new() -> Self {
        let fs = MemFs::new();
        let state = open_state(&fs, Path::new(STATE)).unwrap();
        World {
            fs,
            net: MemNet::new()
                .serve(&url("tool"), archive("tool"))
                .serve(&url("gcc"), archive("gcc")),
            spool: MemSpool::new(),
            locks: MemLocks::new(),
            roots: MemLocks::new(),
            spawn: MemSpawn::new()
                .program("/bin/zsh", |_| Status::exited(0))
                .program("tool", |_| Status::exited(0)),
            helper: MemSpawn::new(),
            host: Host::default(),
            network: NetSettings::default(),
            state,
            mirrors: Vec::new(),
        }
    }

    pub fn sync_caps(&self) -> SyncCaps<'_, MemFs, MemNet, MemSpool, MemLocks, MemSpawn> {
        SyncCaps {
            progress: Default::default(),
            fs: &self.fs,
            net: &self.net,
            spool: &self.spool,
            locks: &self.locks,
            spawn: &self.spawn,
            helper: HelperProcess(&self.helper),
            host: &self.host,
            network: &self.network,
            state: &self.state,
            workspace: Path::new(WORKSPACE),
            downloads: Downloads {
                mirrors: &self.mirrors,
                limits: FetchLimits::default(),
                time: Duration::from_secs(60),
            },
        }
    }

    pub fn launch_caps(&self) -> LaunchCaps<'_, MemFs, MemNet, MemSpool, MemLocks, MemSpawn> {
        LaunchCaps {
            sync: self.sync_caps(),
            roots: &self.roots,
        }
    }

    /// The directory `path` below the state directory.
    pub fn dir(&self, path: &str) -> MemDir {
        let mut dir = self.fs.root().unwrap();
        let whole = format!("{STATE}/{path}");
        for part in whole.split('/').filter(|part| !part.is_empty()) {
            dir = self.fs.open_dir(&dir, &Name::new(part).unwrap()).unwrap();
        }
        dir
    }

    /// The names in the directory `path` below the state directory.
    pub fn names(&self, path: &str) -> Vec<String> {
        self.fs
            .read_dir(&self.dir(path))
            .unwrap()
            .into_iter()
            .map(|name| name.as_os_str().to_str().unwrap().to_owned())
            .collect()
    }

    /// The text of the file `name` in the directory `path`.
    pub fn text(&self, path: &str, name: &str) -> String {
        let bytes = self.fs.read(&self.dir(path), &Name::new(name).unwrap());
        String::from_utf8(bytes.unwrap()).unwrap()
    }
}

/// The spec digest of the first declaration of `name`.
pub fn spec_of(manifest: &Manifest, name: &str) -> spec::SpecDigest {
    let declared = manifest.declared();
    let declaration = declared
        .iter()
        .find(|declaration| declaration.name.as_str() == name)
        .unwrap();
    spec::digest(manifest, declaration)
}
