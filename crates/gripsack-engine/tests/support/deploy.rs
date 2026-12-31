//! Spec: docs/spec/deploy.md
//!
//! A home and a state directory on a `MemFs`, plans built by hand, and the
//! three commands that change the phase: apply, recover and rollback.
use gripsack_engine::deploy::generation::{self, Generation, Mode, Slot};
use gripsack_engine::deploy::observe::{block_digest, temporary};
use gripsack_engine::deploy::stage::{Body, Publish};
use gripsack_engine::deploy::{
    self, Applied, Consent, ConvergeReport, DeployCaps, DeployError, Planned, Settled, hooks,
    lifecycle, recover,
};
use gripsack_engine::env::{State, open_state};
use gripsack_engine::port::{
    Fs, FsRead, Host, MemDir, MemFs, MemLocks, MemSpawn, Name, ObjectKind, Permissions,
};
use gripsack_engine::store::{Area, Sha256};
use gripsack_manifest::document::Format;
use std::io;
use std::path::{Path, PathBuf};

pub const HOME: &str = "/home/u";
pub const STATE: &str = "/state";
pub const WORKSPACE: &str = "/ws";

pub fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// The directory at `path`, without following links.
pub fn dir(fs: &impl FsRead<Dir = MemDir>, path: &str) -> io::Result<MemDir> {
    let mut dir = fs.root()?;
    for part in path.split('/').filter(|part| !part.is_empty()) {
        dir = fs.open_dir(&dir, &name(part))?;
    }
    Ok(dir)
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap()
}

/// Make the directories of `path` and write a file there, as a user would.
pub fn write(fs: &MemFs, path: &str, bytes: &[u8], mode: u32) {
    let (parent, leaf) = split(path);
    let mut dir = fs.root().unwrap();
    for part in parent.split('/').filter(|part| !part.is_empty()) {
        match fs.create_dir(&dir, &name(part), Permissions::new(0o755)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => panic!("{error}"),
        }
        dir = fs.open_dir(&dir, &name(part)).unwrap();
    }
    match fs.unlink(&dir, &name(leaf)) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => panic!("{error}"),
    }
    let mut file = fs
        .create_file(&dir, &name(leaf), Permissions::new(0o600))
        .unwrap();
    fs.write(&mut file, bytes).unwrap();
    fs.set_mode(&file, Permissions::new(mode)).unwrap();
}

pub fn remove(fs: &MemFs, path: &str) {
    let (parent, leaf) = split(path);
    fs.unlink(&dir(fs, parent).unwrap(), &name(leaf)).unwrap();
}

/// What stands at `path`: a file's bytes and bits, a link's target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Nothing,
    File(Vec<u8>, u32),
    Link(PathBuf),
    Dir,
}

pub fn found(fs: &MemFs, path: &str) -> Found {
    let (parent, leaf) = split(path);
    let Ok(dir) = dir(fs, parent) else {
        return Found::Nothing;
    };
    let Ok(meta) = fs.metadata(&dir, &name(leaf)) else {
        return Found::Nothing;
    };
    match meta.kind {
        ObjectKind::File => {
            Found::File(fs.read(&dir, &name(leaf)).unwrap(), meta.permissions.bits())
        }
        ObjectKind::Symlink => Found::Link(fs.read_link(&dir, &name(leaf)).unwrap()),
        ObjectKind::Dir | ObjectKind::Other => Found::Dir,
    }
}

pub fn names(fs: &MemFs, path: &str) -> Vec<String> {
    match dir(fs, path) {
        Ok(dir) => fs
            .read_dir(&dir)
            .unwrap()
            .iter()
            .map(|name| name.as_os_str().to_string_lossy().into_owned())
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// Every name below `path`, recursively, from it.
pub fn tree(fs: &MemFs, path: &str) -> Vec<String> {
    let mut out = Vec::new();
    for entry in names(fs, path) {
        let full = format!("{path}/{entry}");
        out.push(full.clone());
        if found(fs, &full) == Found::Dir {
            out.extend(tree(fs, &full));
        }
    }
    out
}

/// A home with a workspace and a state directory, all durable.
pub fn world() -> MemFs {
    let fs = MemFs::new();
    write(&fs, &format!("{HOME}/.keep"), b"", 0o644);
    write(&fs, &format!("{WORKSPACE}/gripsack.toml"), b"", 0o644);
    open_state(&fs, Path::new(STATE)).unwrap();
    fs.settled()
}

pub fn host() -> Host {
    Host::new([("HOME".into(), HOME.into())], None, [])
}

/// A plan built by hand: what `planned` gives for a home plan.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    slots: Vec<Slot>,
    publish: Vec<Publish>,
    hooks: Vec<generation::Hook>,
    env: Option<String>,
    bin: Option<String>,
}

fn leaf_of(destination: &str) -> Name {
    name(destination.rsplit('/').next().unwrap())
}

impl Plan {
    pub fn new() -> Self {
        Self::default()
    }

    fn slot(destination: &str, mode: Mode, object: Sha256, exec: bool) -> Slot {
        Slot {
            destination: destination.to_owned(),
            mode,
            object,
            exec,
            private: false,
            displaced: None,
            command: false,
            source: None,
            external_target: None,
            keys: None,
        }
    }

    pub fn link(mut self, destination: &str, bytes: &[u8]) -> Self {
        let publish = Publish {
            area: Area::Shared,
            name: leaf_of(destination),
            body: Body::File {
                bytes: bytes.to_vec(),
                executable: false,
            },
        };
        let mut slot = Self::slot(destination, Mode::Link, publish.digest(), false);
        slot.source = Some(format!("{STATE}/{}", publish.path()));
        self.slots.push(slot);
        self.publish.push(publish);
        self
    }

    /// An external link (#613): the slot and descriptor `planned` gives
    /// for `{ symlink = "TARGET" }`.
    pub fn external(mut self, destination: &str, target: &str) -> Self {
        let publish = Publish {
            area: Area::Shared,
            name: leaf_of(destination),
            body: Body::External {
                target: target.to_owned(),
            },
        };
        let mut slot = Self::slot(destination, Mode::Link, publish.digest(), false);
        slot.source = Some(format!("{STATE}/{}", publish.path()));
        slot.external_target = Some(target.to_owned());
        self.slots.push(slot);
        self.publish.push(publish);
        self
    }

    /// A whole-directory link (#612): the slot and shared tree `planned` gives
    /// for `{ link = "dir/", whole = true }`.
    pub fn whole(
        mut self,
        destination: &str,
        entries: Vec<gripsack_engine::store::directory::Entry>,
    ) -> Self {
        use gripsack_engine::store::directory::Kind as WholeEntryKind;
        use gripsack_engine::store::tree::{self, Node};
        let tree_entries = entries
            .iter()
            .map(|e| tree::Entry {
                path: e.rel.as_bytes().to_vec(),
                node: match &e.kind {
                    WholeEntryKind::File { bytes, executable } => Node::File {
                        executable: *executable,
                        content: Sha256::of(bytes),
                    },
                    WholeEntryKind::Link { target } => Node::Link {
                        target: target.as_bytes().to_vec(),
                    },
                    WholeEntryKind::EmptyDir => Node::EmptyDir,
                },
            })
            .collect();
        let digest = tree::digest_of(tree_entries);
        let mut domain = b"gripsack-whole\0".to_vec();
        domain.extend_from_slice(digest.as_bytes());
        let object = Sha256::of(&domain);
        let publish = Publish {
            area: Area::Shared,
            name: leaf_of(destination),
            body: Body::Tree { digest, entries },
        };
        let mut slot = Self::slot(destination, Mode::Whole, object, false);
        slot.source = Some(format!("{STATE}/store/{digest}"));
        self.slots.push(slot);
        self.publish.push(publish);
        self
    }

    pub fn copy(mut self, destination: &str, bytes: &[u8], exec: bool) -> Self {
        let publish = Publish {
            area: Area::Private,
            name: leaf_of(destination),
            body: Body::File {
                bytes: bytes.to_vec(),
                executable: exec,
            },
        };
        self.slots
            .push(Self::slot(destination, Mode::Copy, publish.digest(), exec));
        self.publish.push(publish);
        self
    }

    pub fn seed(self, destination: &str, bytes: &[u8]) -> Self {
        let mut plan = self.copy(destination, bytes, false);
        plan.slots.last_mut().unwrap().mode = Mode::Seed;
        plan
    }

    pub fn absent(mut self, destination: &str) -> Self {
        let object = Sha256::of(b"gripsack-absent\0");
        self.slots
            .push(Self::slot(destination, Mode::Absent, object, false));
        self
    }

    /// Some keys of a file: each path with its value as `format` writes it.
    pub fn patch(mut self, destination: &str, format: Format, keys: &[(&[&str], &str)]) -> Self {
        let held = keys
            .iter()
            .map(|(path, value)| {
                let path = path.iter().map(|&name| name.to_owned()).collect();
                (path, (*value).to_owned())
            })
            .collect();
        let keys = generation::Keys::new(format, held);
        let mut slot = Self::slot(destination, Mode::Patch, keys.object(), false);
        slot.keys = Some(keys);
        self.slots.push(slot);
        self
    }

    /// The last destination with `private = true`.
    pub fn private(mut self) -> Self {
        self.slots.last_mut().unwrap().private = true;
        self
    }

    pub fn block(mut self, destination: &str, content: &[u8]) -> Self {
        let publish = Publish {
            area: Area::Private,
            name: leaf_of(destination),
            body: Body::File {
                bytes: content.to_vec(),
                executable: false,
            },
        };
        let mut slot = Self::slot(destination, Mode::Block, block_digest(content), false);
        slot.source = Some(publish.path());
        self.slots.push(slot);
        self.publish.push(publish);
        self
    }

    /// A hook run by `/bin/sh`, with this script.
    pub fn hook(mut self, hook: &str, script: &[u8]) -> Self {
        let publish = Publish {
            area: Area::Private,
            name: name(&format!("{hook}.sh")),
            body: Body::File {
                bytes: script.to_vec(),
                executable: false,
            },
        };
        self.hooks.push(generation::Hook {
            name: hook.to_owned(),
            digest: Sha256::of(&serde_json::to_vec(&(publish.digest(), "/bin/sh")).unwrap()),
            atoms: Vec::new(),
            after: Vec::new(),
            script: publish.path(),
            program: "/bin/sh".to_owned(),
            argument: None,
            machine: true,
            over: Vec::new(),
            env: Vec::new(),
        });
        self.publish.push(publish);
        self
    }

    pub fn env(mut self, env: &str) -> Self {
        self.env = Some(env.to_owned());
        self
    }

    /// A command of a tool at `destination`, a link to a program with
    /// these bytes; in `~/.local/bin` or the command directory.
    pub fn command(mut self, destination: &str, bytes: &[u8]) -> Self {
        let publish = Publish {
            area: Area::Shared,
            name: leaf_of(destination),
            body: Body::File {
                bytes: bytes.to_vec(),
                executable: true,
            },
        };
        let mut slot = Self::slot(destination, Mode::Link, publish.digest(), false);
        slot.source = Some(format!("{STATE}/{}", publish.path()));
        slot.command = true;
        self.slots.push(slot);
        self.publish.push(publish);
        self
    }

    /// The command directory the generation records (#610).
    pub fn bin(mut self, directory: &str) -> Self {
        self.bin = Some(directory.to_owned());
        self
    }

    pub fn planned(&self) -> Planned {
        let mut slots = self.slots.clone();
        // In a command directory a command is a plain link slot (#610).
        if self.bin.is_some() {
            for slot in &mut slots {
                slot.command = false;
            }
        }
        slots.sort_by(|a, b| a.destination.cmp(&b.destination));
        let mut hooks = self.hooks.clone();
        hooks.sort_by(|a, b| a.name.cmp(&b.name));
        Planned {
            generation: Generation {
                format: generation::FORMAT,
                env: self.env.clone(),
                mirrors: Vec::new(),
                tools: Vec::new(),
                vars: Vec::new(),
                over: Vec::new(),
                hooks,
                bin: self.bin.clone(),
                slots,
            },
            publish: self.publish.clone(),
            tool_copies: std::collections::BTreeMap::new(),
            tool_links: Vec::new(),
        }
    }
}

/// The state directory of `fs`, opened.
pub fn state(fs: &MemFs) -> io::Result<State<MemDir>> {
    open_state(fs, Path::new(STATE)).map_err(|error| match error {
        gripsack_engine::env::EnvError::Io(error)
        | gripsack_engine::env::EnvError::State(gripsack_engine::store::StoreError::Io(error)) => {
            error
        }
        other => io::Error::other(other.to_string()),
    })
}

pub fn caps<'a>(
    fs: &'a MemFs,
    spawn: &'a MemSpawn,
    state: &'a State<MemDir>,
    host: &'a Host,
) -> DeployCaps<'a, MemFs, MemSpawn> {
    DeployCaps {
        fs,
        spawn,
        state,
        host,
        home: Path::new(HOME),
        workspace: Path::new(WORKSPACE),
    }
}

/// An effect's failure as the explorer wants it: the injected crash stays
/// the injected crash.
pub fn io(fs: &MemFs, error: DeployError) -> io::Error {
    if fs.crashed() {
        // Whatever the error was wrapped in, the process is gone: every call
        // now says so.
        return match fs.root() {
            Err(crashed) => crashed,
            Ok(root) => fs
                .read_dir(&root)
                .err()
                .unwrap_or_else(|| io::Error::other("crashed, yet the port answers")),
        };
    }
    match error {
        DeployError::Io(error) => error,
        other => io::Error::other(other.to_string()),
    }
}

/// `grip apply`: recover, stage, commit, converge, then the hooks that are
/// due.
pub fn apply_with(
    fs: &MemFs,
    spawn: &MemSpawn,
    plan: &Plan,
    consent: &Consent,
) -> Result<(Applied, hooks::Ran), DeployError> {
    let state = state(fs)?;
    let host = host();
    let caps = caps(fs, spawn, &state, &host);
    let locks = MemLocks::new();
    let held = lifecycle(&locks)?;
    let (settled, _) = recover(&held, &locks, &caps)?;
    let applied = deploy::apply(&settled, plan.planned(), consent, &caps)?;
    let settled = match &applied {
        Applied::Unchanged(settled)
        | Applied::Drifted { settled, .. }
        | Applied::Converged { settled, .. } => *settled,
        Applied::Refused(_) => settled,
    };
    let ran = hooks::run_due(&settled, &caps)?;
    Ok((applied, ran))
}

pub fn apply(fs: &MemFs, plan: &Plan) -> Result<Applied, DeployError> {
    apply_with(fs, &MemSpawn::new(), plan, &Consent::default()).map(|(applied, _)| applied)
}

pub fn take_over(fs: &MemFs, plan: &Plan) -> Result<Applied, DeployError> {
    let consent = Consent {
        all: true,
        paths: Vec::new(),
    };
    apply_with(fs, &MemSpawn::new(), plan, &consent).map(|(applied, _)| applied)
}

/// What the next command that takes the lifecycle lock does first.
pub fn recovered(fs: &MemFs) -> Result<(Settled, ConvergeReport), DeployError> {
    let state = state(fs)?;
    let host = host();
    let spawn = MemSpawn::new();
    let caps = caps(fs, &spawn, &state, &host);
    let locks = MemLocks::new();
    let held = lifecycle(&locks)?;
    recover(&held, &locks, &caps)
}

/// `grip rollback [N]`.
pub fn rollback(fs: &MemFs, to: Option<u64>) -> Result<(Settled, ConvergeReport), DeployError> {
    let state = state(fs)?;
    let host = host();
    let spawn = MemSpawn::new();
    let caps = caps(fs, &spawn, &state, &host);
    let locks = MemLocks::new();
    let held = lifecycle(&locks)?;
    let (settled, _) = recover(&held, &locks, &caps)?;
    let converging = deploy::rollback(&settled, to, &caps)?;
    deploy::converge(converging, &caps)
}

pub fn home(rest: &str) -> String {
    format!("{HOME}/{rest}")
}

/// Every legacy temporary or visible working slot left below `$HOME`.
pub fn temporaries(fs: &MemFs) -> Vec<String> {
    tree(fs, HOME)
        .into_iter()
        .filter(|path| {
            let name = path.rsplit('/').next().unwrap();
            name.starts_with(".gripsack.") || name.starts_with("gripsack-kept-")
        })
        .collect()
}

pub fn temporary_of(destination: &str) -> String {
    let (parent, leaf) = split(destination);
    format!(
        "{parent}/{}",
        temporary(&name(leaf))
            .unwrap()
            .as_os_str()
            .to_string_lossy()
    )
}

/// The phase on disk.
pub fn phase(fs: &MemFs) -> deploy::Phase {
    deploy::phase(fs, &dir(fs, STATE).unwrap()).unwrap()
}

/// The records under `roots/displaced/`.
pub fn records(fs: &MemFs) -> Vec<deploy::interpret::Record> {
    deploy::interpret::records(fs, &dir(fs, &format!("{STATE}/roots/displaced")).unwrap()).unwrap()
}

/// Whether `private/DIGEST/NAME` holds `bytes`.
pub fn kept(fs: &MemFs, bytes: &[u8]) -> bool {
    names(fs, &format!("{STATE}/private")).iter().any(|digest| {
        names(fs, &format!("{STATE}/private/{digest}"))
            .iter()
            .any(|leaf| {
                matches!(found(fs, &format!("{STATE}/private/{digest}/{leaf}")), Found::File(b, _) if b == bytes)
            })
    })
}

/// The stable link of `~/rest`.
pub fn stable(rest: &str) -> Found {
    Found::Link(PathBuf::from(format!("{STATE}/current/home/{rest}")))
}

/// What a link of the current generation resolves to.
pub fn resolve(fs: &MemFs, rest: &str) -> Option<Vec<u8>> {
    let Found::Link(generation) = found(fs, &format!("{STATE}/current")) else {
        return None;
    };
    let generation = generation.to_str().unwrap();
    let Found::Link(target) = found(fs, &format!("{STATE}/{generation}/home/{rest}")) else {
        return None;
    };
    match found(fs, target.to_str().unwrap()) {
        Found::File(bytes, _) => Some(bytes),
        _ => None,
    }
}

/// `grip release` of the destinations `asked` names, without the workspace.
pub fn release(
    fs: &MemFs,
    asked: &[&str],
) -> Result<Option<(ConvergeReport, Vec<String>)>, DeployError> {
    let state = state(fs)?;
    let host = host();
    let spawn = MemSpawn::new();
    let caps = caps(fs, &spawn, &state, &host);
    let locks = MemLocks::new();
    let held = lifecycle(&locks)?;
    let (settled, _) = recover(&held, &locks, &caps)?;
    let covers = |destination: &str| asked.contains(&destination);
    let Some((converging, going)) = deploy::release(&settled, &covers, &caps)? else {
        return Ok(None);
    };
    let (_, report) = deploy::converge(converging, &caps)?;
    Ok(Some((report, going)))
}
