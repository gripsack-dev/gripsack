//! Spec: docs/spec/gc.md
//!
//! What `gc` reads before it plans (step 2 of the protocol), through
//! `FsRead` alone: the generations and the digests each manifest names, the
//! live roots of every kind expanded to digests, and the names of the
//! objects under `store/` and `private/`. The engine decides nothing here:
//! the [`Inventory`] is data, and `retention::plan` says what goes.
//!
//! Fail closed: a manifest that cannot be read is `E0602`, a root file that
//! cannot be read or parsed is `E0603`, and nothing is deleted. A digest
//! read from a path counts wherever `store/HEX` or `private/HEX` appears in
//! it, so a spelling of the state directory with a link in it keeps what it
//! names.
//!
//! Root files (docs/spec/gc.md, "Root files"): one item per line, `HEX` a
//! store object, `env HEX` a prepared environment under `envs/`, and in a
//! project root `workspace PATH`, the directory whose `gripsack.toml` keeps
//! it. A process root is read only while its lock is held; one whose lock
//! nobody holds belongs to a process that ended and is [`Found::ended`]. A
//! project root whose `gripsack.toml` is gone is [`Found::forgotten`].
//!
//! `envs/` is a second inventory for the same `retention::plan`
//! ([`Found::environments`], #568): its objects are the directories
//! `envs/` holds, its roots the `env HEX` lines of the live roots, and it
//! has no generation. So `T5` and `GC-2` say of it what they say of the
//! store: a directory a live root names is never in the plan, and only
//! what `envs/` holds is.
use super::GcError;
use crate::deploy;
use crate::deploy::generation::Generation;
use crate::deploy::interpret::Record;
use crate::fetch::conda::prefix::RECORD;
use crate::port::{FsRead, Locks, Name, ObjectKind};
use crate::store::{Area, Sha256};
use gripsack_kernel::retention::{Inventory, Pins};
use gripsack_kernel::{Digest, GenerationId, GenerationList};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Component, Path, PathBuf};

/// The directories of the state directory `gc` reads, each `None` when it
/// does not exist.
#[derive(Debug)]
pub struct Dirs<D> {
    /// The state directory's path, for what a diagnostic names.
    pub path: PathBuf,
    pub generations: Option<D>,
    pub store: Option<D>,
    pub private: Option<D>,
    pub envs: Option<D>,
    pub roots: Option<D>,
}

fn name(text: &str) -> io::Result<Name> {
    Ok(Name::new(text)?)
}

/// The directory `text` of `parent`, `None` when there is none.
fn optional<F: FsRead>(fs: &F, parent: &F::Dir, text: &str) -> io::Result<Option<F::Dir>> {
    match fs.open_dir(parent, &name(text)?) {
        Ok(dir) => Ok(Some(dir)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

impl<D> Dirs<D> {
    /// Open what `gc` reads below the state directory `dir` at `path`.
    ///
    /// # Errors
    ///
    /// What the port refuses, but a directory that is not there.
    pub fn open<F: FsRead<Dir = D>>(fs: &F, dir: &D, path: &Path) -> io::Result<Self> {
        Ok(Self {
            path: path.to_path_buf(),
            generations: optional(fs, dir, "generations")?,
            store: optional(fs, dir, "store")?,
            private: optional(fs, dir, "private")?,
            envs: optional(fs, dir, "envs")?,
            roots: optional(fs, dir, "roots")?,
        })
    }

    /// The root of `area`.
    pub fn root(&self, area: Area) -> Option<&D> {
        match area {
            Area::Shared => self.store.as_ref(),
            Area::Private => self.private.as_ref(),
        }
    }
}

/// One live project root and the digests it retains (`#792`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetainedProject {
    pub workspace: PathBuf,
    pub environment: String,
    pub objects: Vec<Sha256>,
}

/// One live process root and the digests it retains (`#792`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetainedProcess {
    pub name: String,
    pub objects: Vec<Sha256>,
}

/// Root-by-root provenance captured alongside [`Found::inventory`] so
/// `gc --dry-run` can explain what keeps the rest without changing the plan
/// (`#792`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RootSources {
    pub projects: Vec<RetainedProject>,
    pub processes: Vec<RetainedProcess>,
    pub displaced_files: usize,
    pub displaced_objects: Vec<Sha256>,
    pub environment_roots: usize,
    pub environment_objects: Vec<Sha256>,
}

/// What `gc` found, and where.
#[derive(Debug)]
pub struct Found {
    pub inventory: Inventory,
    /// Which roots hold each object.
    pub areas: BTreeMap<Sha256, Vec<Area>>,
    /// The process roots whose lock nobody holds.
    pub ended: Vec<Name>,
    /// The project roots whose `gripsack.toml` is gone, and the writes of
    /// one that a crash cut short.
    pub forgotten: Vec<Name>,
    /// `envs/` as `retention::plan` reads it: the directories there as
    /// objects, the environments the live roots name as roots, and no
    /// generation.
    pub environments: Inventory,
    /// Per-root provenance for `gc --dry-run` summaries (`#792`).
    pub root_sources: RootSources,
}

pub fn digest(sha: &Sha256) -> Digest {
    Digest::from_bytes(*sha.as_bytes())
}

pub fn sha(digest: &Digest) -> Sha256 {
    Sha256::from_bytes(*digest.as_bytes())
}

/// Every digest a path names as `store/HEX` or `private/HEX`, at any depth.
pub fn named_in(path: &str) -> Vec<Sha256> {
    let parts: Vec<&str> = Path::new(path)
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => part.to_str(),
            Component::RootDir
            | Component::CurDir
            | Component::ParentDir
            | Component::Prefix(_) => None,
        })
        .collect();
    parts
        .windows(2)
        .filter_map(|pair| match pair {
            [root, hex] if *root == "store" || *root == "private" => Sha256::from_hex(hex),
            _ => None,
        })
        .collect()
}

/// Every prepared environment digest named as `envs/HEX` in a `PATH` value
/// (read from `/proc/*/environ`, `#326`).
pub fn named_envs_in_path(path_value: &str) -> Vec<Sha256> {
    let mut found = Vec::new();
    for entry in path_value.split(':').filter(|entry| !entry.is_empty()) {
        let parts: Vec<&str> = Path::new(entry)
            .components()
            .filter_map(|component| match component {
                Component::Normal(part) => part.to_str(),
                Component::RootDir
                | Component::CurDir
                | Component::ParentDir
                | Component::Prefix(_) => None,
            })
            .collect();
        for pair in parts.windows(2) {
            if let ["envs", hex] = pair
                && let Some(sha) = Sha256::from_hex(hex)
            {
                found.push(sha);
            }
        }
    }
    found
}

/// Prepared environments (`envs/HEX`) currently present on the `PATH` of any
/// readable live process in `/proc/*/environ` (`#326`).
///
/// Walks `/proc` through `FsRead` alone (zero ambient filesystem access).
/// Missing `/proc`, unreadable processes (`EACCES`/`EPERM`), or processes that
/// exit mid-scan (`ENOENT`/`ESRCH`) are skipped silently.
pub fn live_proc_envs<F: FsRead>(fs: &F) -> BTreeSet<Sha256> {
    let mut found = BTreeSet::new();
    let Ok(root) = fs.root() else {
        return found;
    };
    let Ok(proc_name) = Name::new("proc") else {
        return found;
    };
    let Ok(proc_dir) = fs.open_dir(&root, &proc_name) else {
        return found;
    };
    let Ok(entries) = fs.read_dir(&proc_dir) else {
        return found;
    };
    let Ok(environ_name) = Name::new("environ") else {
        return found;
    };
    for entry in entries {
        let is_pid = entry
            .as_os_str()
            .as_encoded_bytes()
            .iter()
            .all(u8::is_ascii_digit);
        if !is_pid {
            continue;
        }
        let Ok(pid_dir) = fs.open_dir(&proc_dir, &entry) else {
            continue;
        };
        let Ok(bytes) = fs.read(&pid_dir, &environ_name) else {
            continue;
        };
        for item in bytes.split(|byte| *byte == 0) {
            if let Some(value) = item.strip_prefix(b"PATH=") {
                found.extend(named_envs_in_path(&String::from_utf8_lossy(value)));
            }
        }
    }
    found
}

/// What a generation names: as an entry (its objects, the sources of its
/// links and blocks, its tools' trees, its hooks' scripts and programs and
/// what their variables name), and as displaced.
pub fn pins(generation: &Generation) -> (Vec<Sha256>, Vec<Sha256>) {
    let mut entries = Vec::new();
    let mut displaced = Vec::new();
    for slot in &generation.slots {
        entries.push(slot.object);
        if let Some(source) = &slot.source {
            entries.extend(named_in(source));
        }
        if let Some(kept) = slot.displaced {
            displaced.push(kept.object);
        }
    }
    entries.extend(generation.tools.iter().filter_map(|(_, tree)| *tree));
    for hook in &generation.hooks {
        entries.extend(named_in(&hook.script));
        entries.extend(named_in(&hook.program));
        for (_, value) in &hook.env {
            entries.extend(named_in(value));
        }
    }
    (entries, displaced)
}

/// What one root file says.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RootFile {
    pub objects: Vec<Sha256>,
    pub envs: Vec<Sha256>,
    pub workspace: Option<PathBuf>,
    /// (projects) the environment's name; `default` for the default.
    pub environment: Option<String>,
}

/// Parse a root file; `None` for a line that is none of its forms.
pub fn parse_root(text: &str) -> Option<RootFile> {
    let mut root = RootFile::default();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if let Some(env) = line.strip_prefix("env ") {
            root.envs.push(Sha256::from_hex(env.trim())?);
        } else if let Some(path) = line.strip_prefix("workspace ") {
            let path = PathBuf::from(path.trim());
            if !path.is_absolute() || root.workspace.is_some() {
                return None;
            }
            root.workspace = Some(path);
        } else if let Some(name) = line.strip_prefix("environment ") {
            if root.environment.is_some() {
                return None;
            }
            root.environment = Some(name.trim().to_owned());
        } else {
            root.objects.push(Sha256::from_hex(line)?);
        }
    }
    Some(root)
}

fn unreadable(path: PathBuf, why: impl ToString) -> GcError {
    GcError::Root {
        path,
        why: why.to_string(),
    }
}

/// A directory of `roots/` and the names in it.
type Listed<D> = (D, Vec<Name>);

/// The directory `roots/KIND/` and the names in it; nothing when it is not
/// there.
fn root_dir<F: FsRead>(
    fs: &F,
    dirs: &Dirs<F::Dir>,
    kind: &str,
) -> Result<Option<Listed<F::Dir>>, GcError> {
    let path = dirs.path.join("roots").join(kind);
    let Some(roots) = &dirs.roots else {
        return Ok(None);
    };
    let Some(dir) = optional(fs, roots, kind).map_err(|error| unreadable(path.clone(), error))?
    else {
        return Ok(None);
    };
    let names = fs.read_dir(&dir).map_err(|error| unreadable(path, error))?;
    Ok(Some((dir, names)))
}

/// A root file read and parsed, or `E0603` naming it.
fn read_root<F: FsRead>(fs: &F, dir: &F::Dir, file: &Name, at: &Path) -> Result<RootFile, GcError> {
    let bytes = fs
        .read(dir, file)
        .map_err(|error| unreadable(at.into(), error))?;
    let text = std::str::from_utf8(&bytes).map_err(|error| unreadable(at.into(), error))?;
    parse_root(text).ok_or_else(|| {
        unreadable(
            at.into(),
            "a line is none of `HEX`, `env HEX` and `workspace PATH`",
        )
    })
}

/// Every digest the links below `dir` resolve into.
fn linked<F: FsRead>(fs: &F, dir: &F::Dir, out: &mut BTreeSet<Sha256>) -> io::Result<()> {
    for entry in fs.read_dir(dir)? {
        match fs.metadata(dir, &entry)?.kind {
            ObjectKind::Symlink => {
                let target = fs.read_link(dir, &entry)?;
                out.extend(named_in(&target.to_string_lossy()));
            }
            ObjectKind::Dir => linked(fs, &fs.open_dir(dir, &entry)?, out)?,
            ObjectKind::File | ObjectKind::Other => {}
        }
    }
    Ok(())
}

/// What the prepared environment `envs/HEX` keeps: the trees its links
/// resolve into. One that is not there keeps nothing: it is derived, and
/// the next `sync` makes it again.
fn environment<F: FsRead>(
    fs: &F,
    dirs: &Dirs<F::Dir>,
    env: &Sha256,
    out: &mut BTreeSet<Sha256>,
) -> Result<(), GcError> {
    let at = dirs.path.join("envs").join(env.to_string());
    let Some(envs) = &dirs.envs else {
        return Ok(());
    };
    let dir = match fs.open_dir(envs, &env.name()?) {
        Ok(dir) => dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(unreadable(at, error)),
    };
    linked(fs, &dir, out).map_err(|error| unreadable(at, error))
}

/// The record a Conda prefix keeps of its packages, if `object` is one.
fn prefix_record<F: FsRead>(fs: &F, object: &F::Dir) -> io::Result<Option<Vec<u8>>> {
    let mut dir = None;
    let (parents, leaf) = RECORD.rsplit_once('/').unwrap_or(("", RECORD));
    for part in parents.split('/').filter(|part| !part.is_empty()) {
        let parent = dir.as_ref().unwrap_or(object);
        match fs.metadata(parent, &name(part)?) {
            Ok(found) if found.kind == ObjectKind::Dir => {
                dir = Some(fs.open_dir(parent, &name(part)?)?);
            }
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
    }
    match fs.read(dir.as_ref().unwrap_or(object), &name(leaf)?) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// What a live object depends on: the packages a Conda prefix records,
/// `ARCHIVE TREE` per line, both kept.
fn dependencies<F: FsRead>(
    fs: &F,
    dirs: &Dirs<F::Dir>,
    object: &Sha256,
    out: &mut BTreeSet<Sha256>,
) -> Result<(), GcError> {
    for (area, root_name) in [(Area::Shared, "store"), (Area::Private, "private")] {
        let Some(root) = dirs.root(area) else {
            continue;
        };
        let at = dirs
            .path
            .join(root_name)
            .join(object.to_string())
            .join(RECORD);
        let dir = match fs.open_dir(root, &object.name()?) {
            Ok(dir) => dir,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(unreadable(at, error)),
        };
        let Some(bytes) = prefix_record(fs, &dir).map_err(|error| unreadable(at.clone(), error))?
        else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let mut digests = line.split_whitespace().map(Sha256::from_hex);
            match (digests.next(), digests.next(), digests.next()) {
                (Some(Some(archive)), Some(Some(tree)), None) => {
                    out.insert(archive);
                    out.insert(tree);
                }
                _ => return Err(unreadable(at, "a line is not `ARCHIVE TREE`")),
            }
        }
    }
    Ok(())
}

/// `digests` with what each of them depends on, as the kernel's digests.
fn closed<F: FsRead>(
    fs: &F,
    dirs: &Dirs<F::Dir>,
    digests: impl IntoIterator<Item = Sha256>,
) -> Result<Vec<Digest>, GcError> {
    let named: BTreeSet<Sha256> = digests.into_iter().collect();
    let mut all = named.clone();
    for object in &named {
        dependencies(fs, dirs, object, &mut all)?;
    }
    Ok(all.iter().map(digest).collect())
}

/// The objects the records of `roots/displaced/` name. A record whose
/// write was cut short (`NAME.new`) keeps what it names when it can be
/// read, and is otherwise what a crash left; any other record that cannot
/// be read is `E0603`.
fn displaced<F: FsRead>(fs: &F, dirs: &Dirs<F::Dir>) -> Result<Vec<Sha256>, GcError> {
    let mut out = Vec::new();
    let Some((dir, names)) = root_dir(fs, dirs, "displaced")? else {
        return Ok(out);
    };
    for file in names {
        let at = dirs.path.join("roots/displaced").join(file.as_path());
        let cut_short = file.as_os_str().to_string_lossy().ends_with(".new");
        let parsed = fs
            .read(&dir, &file)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                serde_json::from_slice::<Record>(&bytes).map_err(|error| error.to_string())
            });
        match parsed {
            Ok(record) => out.push(record.object),
            Err(_) if cut_short => {}
            Err(why) => return Err(unreadable(at, why)),
        }
    }
    Ok(out)
}

/// Canonicalize raw generation numbers to strictly ascending, duplicate-free order.
pub(crate) fn canonical_numbers(mut numbers: Vec<u64>) -> Vec<u64> {
    numbers.sort_unstable();
    numbers.dedup();
    numbers
}

/// The generations under `generations/`, ascending, once each.
///
/// # Errors
///
/// What the port refuses.
pub fn numbers<F: FsRead>(fs: &F, generations: Option<&F::Dir>) -> io::Result<Vec<u64>> {
    let Some(generations) = generations else {
        return Ok(Vec::new());
    };
    Ok(canonical_numbers(deploy::commit::numbers(fs, generations)?))
}

/// The generations as the kernel admits them.
///
/// # Errors
///
/// `E0509` if they do not ascend, which [`numbers`] rules out.
pub fn generation_list(numbers: &[u64]) -> Result<GenerationList, GcError> {
    GenerationList::new(numbers.iter().copied().map(GenerationId::new).collect())
        .ok_or_else(|| GcError::Internal("the generations do not ascend".into()))
}

/// The environments `workspace/gripsack.toml` declares, `default` among
/// them; `None` when the file is gone.
///
/// # Errors
///
/// Why the file cannot be read or is refused: `gc` does not guess what a
/// workspace still needs.
fn declared<F: FsRead>(fs: &F, workspace: &Path) -> Result<Option<BTreeSet<String>>, String> {
    let path = workspace.join(crate::workspace::MANIFEST);
    let dir = match crate::workspace::reach(fs, workspace) {
        Ok(mut reached) => match reached.dirs.pop() {
            Some(dir) => dir,
            None => return Ok(None),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("`{}`: {error}", workspace.display())),
    };
    let name = Name::new(crate::workspace::MANIFEST).map_err(|error| error.to_string())?;
    let bytes = match fs.read(&dir, &name) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("`{}` cannot be read: {error}", path.display())),
    };
    let text =
        String::from_utf8(bytes).map_err(|_| format!("`{}` is not UTF-8", path.display()))?;
    let mut sources = gripsack_manifest::diag::Sources::new();
    let file = sources.add(path.display().to_string(), text.as_str());
    let manifest = gripsack_manifest::read(file, &text)
        .map_err(|_| format!("`{}` is refused: `grip check` says why", path.display()))?;
    let mut names: BTreeSet<String> = manifest
        .environments()
        .keys()
        .map(|name| name.as_str().to_owned())
        .collect();
    names.insert(gripsack_manifest::resolve::DEFAULT.to_owned());
    Ok(Some(names))
}

/// Objects currently leased by live process roots (`roots/processes/ID` whose
/// flock is held), expanded through referenced `envs/` directories and Conda
/// prefix `conda-meta/gripsack-packages` records (`#790`).
///
/// Fails closed: if any held process root file cannot be read or parsed, or if
/// an `envs/` or Conda prefix dependency record cannot be read, returns
/// `Ok(None)` so `doctor --repair` defers retirement conservatively.
pub fn leased_by_processes<F: FsRead, L: Locks>(
    fs: &F,
    dirs: &Dirs<F::Dir>,
    processes: &L,
) -> Result<Option<BTreeSet<Sha256>>, GcError> {
    let mut named: BTreeSet<Sha256> = BTreeSet::new();
    let mut envs: BTreeSet<Sha256> = live_proc_envs(fs);
    if let Some((dir, names)) = root_dir(fs, dirs, "processes")? {
        for file in names {
            if crate::env::roots::unfinished(&file) {
                continue;
            }
            let at = dirs.path.join("roots/processes").join(file.as_path());
            let live = match processes.held(&file) {
                Ok(live) => live,
                Err(_) => return Ok(None),
            };
            if !live {
                continue;
            }
            let Ok(root) = read_root(fs, &dir, &file, &at) else {
                return Ok(None);
            };
            named.extend(root.objects);
            envs.extend(root.envs);
        }
    }
    for env in &envs {
        if environment(fs, dirs, env, &mut named).is_err() {
            return Ok(None);
        }
    }
    let mut all = named.clone();
    for object in &named {
        if dependencies(fs, dirs, object, &mut all).is_err() {
            return Ok(None);
        }
    }
    Ok(Some(all))
}

/// The roots of every kind but the generations, expanded to digests, and
/// the environments they name, plus per-root provenance for `--dry-run` (`#792`).
fn roots<F: FsRead, L: Locks>(
    fs: &F,
    dirs: &Dirs<F::Dir>,
    processes: &L,
    ended: &mut Vec<Name>,
    forgotten: &mut Vec<Name>,
) -> Result<(Vec<Digest>, BTreeSet<Sha256>, RootSources), GcError> {
    let displaced_list = displaced(fs, dirs)?;
    let mut named: BTreeSet<Sha256> = displaced_list.iter().copied().collect();
    let mut envs: BTreeSet<Sha256> = live_proc_envs(fs);
    let mut sources = RootSources {
        displaced_files: displaced_list.len(),
        displaced_objects: closed(fs, dirs, displaced_list)?.iter().map(sha).collect(),
        ..RootSources::default()
    };
    if let Some((dir, names)) = root_dir(fs, dirs, "processes")? {
        for file in names {
            let at = dirs.path.join("roots/processes").join(file.as_path());
            let live = processes
                .held(&file)
                .map_err(|error| unreadable(at.clone(), error))?;
            if !live {
                ended.push(file);
                continue;
            }
            let root = read_root(fs, &dir, &file, &at)?;
            let mut own: BTreeSet<Sha256> = root.objects.iter().copied().collect();
            for env in &root.envs {
                environment(fs, dirs, env, &mut own)?;
            }
            let closed_own: Vec<Sha256> = closed(fs, dirs, own)?.iter().map(sha).collect();
            sources.processes.push(RetainedProcess {
                name: file.as_os_str().to_string_lossy().into_owned(),
                objects: closed_own,
            });
            named.extend(root.objects);
            envs.extend(root.envs);
        }
    }
    let mut env_root_objs: BTreeSet<Sha256> = BTreeSet::new();
    if let Some((dir, names)) = root_dir(fs, dirs, "environments")? {
        for file in names {
            let at = dirs.path.join("roots/environments").join(file.as_path());
            let root = read_root(fs, &dir, &file, &at)?;
            sources.environment_roots = sources.environment_roots.saturating_add(1);
            env_root_objs.extend(root.objects.iter().copied());
            for env in &root.envs {
                environment(fs, dirs, env, &mut env_root_objs)?;
            }
            named.extend(root.objects);
            envs.extend(root.envs);
        }
    }
    if !env_root_objs.is_empty() {
        sources.environment_objects = closed(fs, dirs, env_root_objs)?.iter().map(sha).collect();
    }
    let mut workspaces: BTreeMap<PathBuf, Option<BTreeSet<String>>> = BTreeMap::new();
    if let Some((dir, names)) = root_dir(fs, dirs, "projects")? {
        for file in names {
            // No writer runs while `gc` holds the store lock alone.
            if crate::env::roots::unfinished(&file) {
                forgotten.push(file);
                continue;
            }
            let at = dirs.path.join("roots/projects").join(file.as_path());
            let root = read_root(fs, &dir, &file, &at)?;
            let Some(workspace) = &root.workspace else {
                return Err(unreadable(at, "it names no `workspace PATH`"));
            };
            let Some(environment_name) = &root.environment else {
                return Err(unreadable(at, "it names no `environment NAME`"));
            };
            // A workspace whose `gripsack.toml` is gone, or that no longer
            // declares the environment, keeps nothing, and its root goes.
            let declared = match workspaces.get(workspace) {
                Some(declared) => declared.clone(),
                None => {
                    let declared =
                        declared(fs, workspace).map_err(|why| unreadable(at.clone(), why))?;
                    workspaces.insert(workspace.clone(), declared.clone());
                    declared
                }
            };
            let live = declared.is_some_and(|names| names.contains(environment_name));
            if live {
                let mut own: BTreeSet<Sha256> = root.objects.iter().copied().collect();
                for env in &root.envs {
                    environment(fs, dirs, env, &mut own)?;
                }
                let closed_own: Vec<Sha256> = closed(fs, dirs, own)?.iter().map(sha).collect();
                sources.projects.push(RetainedProject {
                    workspace: workspace.clone(),
                    environment: environment_name.clone(),
                    objects: closed_own,
                });
                named.extend(root.objects);
                envs.extend(root.envs);
            } else {
                forgotten.push(file);
            }
        }
    }
    sources.projects.sort_by(|a, b| {
        (&a.workspace, a.environment.as_str()).cmp(&(&b.workspace, b.environment.as_str()))
    });
    sources.processes.sort_by(|a, b| a.name.cmp(&b.name));
    for env in &envs {
        environment(fs, dirs, env, &mut named)?;
    }
    Ok((closed(fs, dirs, named)?, envs, sources))
}

/// The directories `envs/` holds, by the digest that names each. A name
/// that is no digest is not a prepared environment and is left alone.
fn prepared<F: FsRead>(fs: &F, dirs: &Dirs<F::Dir>) -> io::Result<Vec<Digest>> {
    let Some(envs) = &dirs.envs else {
        return Ok(Vec::new());
    };
    let mut found: Vec<Sha256> = fs
        .read_dir(envs)?
        .iter()
        .filter_map(|entry| entry.as_os_str().to_str().and_then(Sha256::from_hex))
        .collect();
    found.sort();
    found.dedup();
    Ok(found.iter().map(digest).collect())
}

/// Read everything `retention::plan` needs, with `current` and `pending` as
/// the phase on disk gives them.
///
/// # Errors
///
/// `E0602` for a manifest that cannot be read, or a `current` or `pending`
/// with no generation; `E0603` for a root that cannot be read; `E0509` for
/// what the port refuses otherwise.
pub fn read<F: FsRead, L: Locks>(
    fs: &F,
    dirs: &Dirs<F::Dir>,
    current: Option<u64>,
    pending: Option<u64>,
    processes: &L,
) -> Result<Found, GcError> {
    let current = current.filter(|number| *number != 0);
    let pending = pending.filter(|number| *number != 0);
    let numbers = numbers(fs, dirs.generations.as_ref())?;
    for number in current.iter().chain(pending.iter()) {
        if !numbers.contains(number) {
            return Err(GcError::Manifest {
                generation: *number,
                why: "its directory is missing".into(),
            });
        }
    }
    let mut manifests = Vec::new();
    if let Some(generations) = &dirs.generations {
        for number in &numbers {
            let generation =
                deploy::read_generation(fs, generations, *number).map_err(|error| {
                    let missing = error
                        .io()
                        .is_some_and(|error| error.kind() == io::ErrorKind::NotFound);
                    GcError::Manifest {
                        generation: *number,
                        why: if missing {
                            "it is missing".into()
                        } else {
                            error.to_string()
                        },
                    }
                })?;
            let (entries, mut kept) = pins(&generation);
            kept.sort();
            kept.dedup();
            manifests.push(Pins {
                generation: GenerationId::new(*number),
                entries: closed(fs, dirs, entries)?,
                displaced: kept.iter().map(digest).collect(),
            });
        }
    }
    let mut ended = Vec::new();
    let mut forgotten = Vec::new();
    let (roots, envs, root_sources) = roots(fs, dirs, processes, &mut ended, &mut forgotten)?;
    let mut areas: BTreeMap<Sha256, Vec<Area>> = BTreeMap::new();
    for area in [Area::Shared, Area::Private] {
        let Some(root) = dirs.root(area) else {
            continue;
        };
        for entry in fs.read_dir(root)? {
            if let Some(object) = entry.as_os_str().to_str().and_then(Sha256::from_hex) {
                areas.entry(object).or_default().push(area);
            }
        }
    }
    let objects = areas.keys().map(digest).collect();
    Ok(Found {
        inventory: Inventory {
            generations: generation_list(&numbers)?,
            current: current.map(GenerationId::new),
            pending: pending.map(GenerationId::new),
            manifests,
            roots,
            objects,
        },
        areas,
        ended,
        forgotten,
        environments: Inventory {
            generations: generation_list(&[])?,
            current: None,
            pending: None,
            manifests: Vec::new(),
            roots: envs.iter().map(digest).collect(),
            objects: prepared(fs, dirs)?,
        },
        root_sources,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_names_the_objects_below_either_root() {
        let a = Sha256::of(b"a");
        let b = Sha256::of(b"b");
        assert_eq!(named_in(&format!("/state/store/{a}/bin/tool")), vec![a]);
        assert_eq!(named_in(&format!("private/{b}/.bashrc")), vec![b]);
        assert_eq!(
            named_in(&format!("/x/store/{a}/lib/private/{b}/y")),
            vec![a, b]
        );
        assert!(named_in("/home/u/ws/store/notahash").is_empty());
    }

    #[test]
    fn a_root_file_is_digests_environments_and_one_workspace_and_name() {
        let a = Sha256::of(b"a");
        let e = Sha256::of(b"e");
        assert_eq!(
            parse_root(&format!("workspace /ws\nenvironment cpp\nenv {e}\n{a}\n\n")),
            Some(RootFile {
                objects: vec![a],
                envs: vec![e],
                workspace: Some(PathBuf::from("/ws")),
                environment: Some("cpp".into()),
            })
        );
        assert_eq!(parse_root("environment a\nenvironment b\n"), None);
        assert_eq!(parse_root("what\n"), None);
        assert_eq!(parse_root("workspace relative\n"), None);
        assert_eq!(
            parse_root(&format!("{a}\nworkspace /a\nworkspace /b\n")),
            None
        );
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    #[kani::unwind(9)]
    fn kani_canonical_slots_strictly_ascending() {
        let raw: [u64; 6] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= raw.len());
        let canon = canonical_numbers(raw[..len].to_vec());
        let ids: Vec<GenerationId> = canon.iter().copied().map(GenerationId::new).collect();
        assert!(gripsack_kernel::generation::strictly_ascending(&ids));
        assert!(generation_list(&canon).is_ok());
    }
}
