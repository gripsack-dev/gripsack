//! Spec: docs/spec/deploy.md
//!
//! Writing `generations/N` under `staging/` and renaming it into place.

use super::super::generation::{Generation, Mode};
use super::super::{DeployError, Layout};
use super::present::described;
use super::{FILE, MANIFEST, PRIVATE, SHARED};
use crate::fs_exec::{self, Slots};
use crate::port::{Fs, Name, Permissions};
use crate::session::{ResolvedPart, ResolvedVar};
use crate::state::home::State;
use crate::store::object;
use gripsack_kernel::fs_plan;
use std::io;
use std::path::{Path, PathBuf};

/// Write `generations/N`: built under `staging/`, given its modes, synced,
/// and renamed into place, so one that exists is complete. Each file is
/// synced once when written and each directory once when the build leaves
/// it, after everything in it and before its parent; the root is synced
/// last (#646, `DEP-41`).
pub(super) fn write_generation<F: Fs>(
    fs: &F,
    state: &State<F::Dir>,
    layout: &Layout<F::Dir>,
    generation: &Generation,
    tool_links: &[(String, PathBuf)],
    number: u64,
) -> Result<(), DeployError> {
    let home = state.home();
    let staged = object::stage(home, fs)?;
    let built = build_tree(fs, state.path(), staged.root(), generation, tool_links);
    if let Err(error) = built {
        object::abandon(staged, home, fs);
        return Err(error);
    }
    let number_name = Name::new(number.to_string()).map_err(io::Error::from)?;
    let mut slots = Slots::new();
    let staging_slot = slots.push_dir(home.staging())?;
    let staged_slot = slots.push_dir(staged.root())?;
    let generations_slot = slots.push_dir(&layout.generations)?;
    let staged_name = slots.push_name(staged.name().clone())?;
    let number_slot = slots.push_name(number_name)?;
    let ops = [
        fs_plan::Op::SetDirMode {
            dir: staged_slot,
            mode: 0o711,
        },
        fs_plan::Op::SyncDir { dir: staged_slot },
        fs_plan::Op::RenameNoReplace {
            src_dir: staging_slot,
            src_name: staged_name,
            dst_dir: generations_slot,
            dst_name: number_slot,
        },
        fs_plan::Op::SyncDir {
            dir: generations_slot,
        },
        fs_plan::Op::SyncDir { dir: staging_slot },
    ];
    fs_exec::run(fs, &ops, &[generations_slot], &mut slots)?;
    Ok(())
}

/// The links `generations/N/tools/` has.
pub(super) fn tool_links<F: Fs>(
    fs: &F,
    generations: &F::Dir,
    number: u64,
) -> io::Result<Vec<(String, PathBuf)>> {
    let generation = fs.open_dir(generations, &named(&number.to_string())?)?;
    let tools = match fs.open_dir(&generation, &named("tools")?) {
        Ok(tools) => tools,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut links = Vec::new();
    for name in fs.read_dir(&tools)? {
        let target = fs.read_link(&tools, &name)?;
        links.push((name.as_os_str().to_string_lossy().into_owned(), target));
    }
    links.sort();
    Ok(links)
}

/// Everything in the generation's directory, synced but for `root` itself.
fn build_tree<F: Fs>(
    fs: &F,
    state: &Path,
    root: &F::Dir,
    generation: &Generation,
    tool_links: &[(String, PathBuf)],
) -> Result<(), DeployError> {
    let mut file = fs.create_file(root, &named(MANIFEST)?, FILE)?;
    fs.write(&mut file, &generation.encode())?;
    fs.set_mode(&file, FILE)?;
    fs.sync_file(&file)?;
    write_links(fs, root, &served_links(fs, state, generation)?)?;
    // The trees no link was written in are there, empty, synced together
    // with `commands` and `session` in one depth-1 `sync_dirs` round (#860).
    let mut depth1_dirs = Vec::new();
    for top in ["home", "root", "bin"] {
        let top = named(top)?;
        match fs.metadata(root, &top) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                depth1_dirs.push(building(fs, root, &top, SHARED)?);
            }
            Err(error) => return Err(error.into()),
        }
    }
    if let Some(bin) = &generation.bin {
        depth1_dirs.push(command_view(fs, root, bin, generation)?);
    }
    // With `[env]` tool references, write `generations/N/tools/NAME` so
    // home sessions point through `$GRIPSACK_HOME/current/tools/NAME` (#539).
    if !tool_links.is_empty() {
        let tools_dir = building(fs, root, &named("tools")?, SHARED)?;
        for (tool_name, target) in tool_links {
            fs.symlink(&tools_dir, &named(tool_name)?, target)?;
        }
        depth1_dirs.push(tools_dir);
    }
    if !depth1_dirs.is_empty()
        && (fs.sync_batch_limit() <= 2 || depth1_dirs.len() >= fs.sync_batch_limit())
    {
        let depth1_refs: Vec<&F::Dir> = depth1_dirs.iter().collect();
        fs.sync_dirs(&depth1_refs)?;
        depth1_dirs.clear();
    }
    depth1_dirs.push(session_dir(fs, root, generation)?);
    let depth1_refs: Vec<&F::Dir> = depth1_dirs.iter().collect();
    fs.sync_dirs(&depth1_refs)?;
    Ok(())
}

fn named(text: &str) -> io::Result<Name> {
    Ok(Name::new(text)?)
}

/// Every link the generation serves, `(path, target)`, in order of its path,
/// so that what one directory holds is written in one run and the directory
/// is synced once.
fn served_links<'a, F: Fs>(
    fs: &F,
    state: &Path,
    generation: &'a Generation,
) -> Result<Vec<(String, &'a String)>, DeployError> {
    let mut links: Vec<(String, &String)> = Vec::new();
    for slot in &generation.slots {
        let (Mode::Link | Mode::Whole, Some(source), Some(served)) =
            (slot.mode, &slot.source, slot.served())
        else {
            continue;
        };
        // An external link names its target as written, once the
        // descriptor it is published as says the same (#613).
        let source = match &slot.external_target {
            Some(target) => {
                described(fs, state, slot, target)?;
                target
            }
            None => source,
        };
        links.push((served, source));
    }
    links.sort();
    Ok(links)
}

/// Write `links`, ordered by path, syncing each directory once it is left.
fn write_links<F: Fs>(fs: &F, root: &F::Dir, links: &[(String, &String)]) -> io::Result<()> {
    let mut open = Open::default();
    for (served, source) in links {
        let mut parts: Vec<&str> = served.split('/').collect();
        let Some(leaf) = parts.pop() else {
            continue;
        };
        let dir = open.enter(fs, root, &parts)?;
        fs.symlink(
            dir.unwrap_or(root),
            &named(leaf)?,
            Path::new(source.as_str()),
        )?;
    }
    open.enter(fs, root, &[])?;
    open.flush(fs)
}

/// With a command directory, the view its hooks find commands through (#610):
/// each link of the generation directly in that directory, to what the link
/// reaches.
fn command_view<F: Fs>(
    fs: &F,
    root: &F::Dir,
    bin: &str,
    generation: &Generation,
) -> io::Result<F::Dir> {
    let commands = building(fs, root, &named("commands")?, SHARED)?;
    for slot in &generation.slots {
        let leaf = slot
            .destination
            .strip_prefix(bin)
            .and_then(|rest| rest.strip_prefix('/'))
            .filter(|leaf| !leaf.contains('/'));
        let reaches = slot.external_target.as_ref().or(slot.source.as_ref());
        let (Mode::Link | Mode::Whole, Some(leaf), Some(reaches)) = (slot.mode, leaf, reaches)
        else {
            continue;
        };
        fs.symlink(&commands, &named(leaf)?, Path::new(reaches))?;
    }
    Ok(commands)
}

/// `session/`: the files a shell sources, synced in batches.
fn session_dir<F: Fs>(fs: &F, root: &F::Dir, generation: &Generation) -> io::Result<F::Dir> {
    let session = building(fs, root, &named("session")?, PRIVATE)?;
    let mut vars: Vec<(String, ResolvedVar)> = generation
        .vars
        .iter()
        .map(|(name, value, under)| {
            let part = if *under {
                ResolvedPart::UnderHome(value.clone())
            } else {
                ResolvedPart::Literal(value.clone())
            };
            (name.clone(), ResolvedVar::Parts(vec![part]))
        })
        .chain(generation.over.iter().cloned())
        .collect();
    vars.sort_by(|a, b| a.0.cmp(&b.0));
    let file_batch = if fs.sync_batch_limit() <= 2 {
        1
    } else {
        fs.sync_batch_limit()
    };
    let mut session_files = Vec::new();
    for (file_name, text) in crate::session::session(&vars) {
        let mut file = fs.create_file(&session, &named(file_name)?, FILE)?;
        fs.write(&mut file, text.as_bytes())?;
        fs.set_mode(&file, FILE)?;
        session_files.push(file);
        if session_files.len() >= file_batch {
            fs.sync_files(&session_files)?;
            session_files.clear();
        }
    }
    if !session_files.is_empty() {
        fs.sync_files(&session_files)?;
    }
    Ok(session)
}

/// The directory `name` of `parent` in a tree being built under `staging/`,
/// made with `mode` when it is not there yet. No barrier here: nobody else
/// sees the tree before it is renamed, and the build syncs each directory
/// once, when it is done with it.
fn building<F: Fs>(fs: &F, parent: &F::Dir, name: &Name, mode: Permissions) -> io::Result<F::Dir> {
    match fs.create_dir(parent, name, mode) {
        Ok(()) => {
            let made = fs.open_dir(parent, name)?;
            // The umask has no say.
            fs.set_dir_mode(&made, mode)?;
            Ok(made)
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => fs.open_dir(parent, name),
        Err(error) => Err(error),
    }
}

/// The directories a generation's build is in, outermost first, each with
/// the path that reached it. Directories left behind are bucketed by depth and
/// synced deepest-first in batches via `Fs::sync_dirs` (`#646`, `#860`), so
/// every child is still durable strictly before its parent (`DEP-41`) while
/// sibling directories share journal commits.
struct Open<D> {
    held: Vec<(String, D)>,
    deferred: Vec<Vec<D>>,
    deferred_count: usize,
}

const GENERATION_DIR_SYNC_BATCH: usize = 256;

impl<D> Default for Open<D> {
    fn default() -> Self {
        Self {
            held: Vec::new(),
            deferred: Vec::new(),
            deferred_count: 0,
        }
    }
}

impl<D> Open<D> {
    /// Be in the directory `parts` below `root`, made `SHARED` where it is
    /// not there yet. `None` is `root` itself.
    fn enter<F: Fs<Dir = D>>(
        &mut self,
        fs: &F,
        root: &D,
        parts: &[&str],
    ) -> io::Result<Option<&D>> {
        let mut kept = 0;
        for ((held, _), part) in self.held.iter().zip(parts) {
            if held != part {
                break;
            }
            kept += 1;
        }
        while self.held.len() > kept {
            let depth = self.held.len().saturating_sub(1);
            if let Some((_, dir)) = self.held.pop() {
                if self.deferred.len() <= depth {
                    self.deferred.resize_with(depth.saturating_add(1), Vec::new);
                }
                if let Some(bucket) = self.deferred.get_mut(depth) {
                    bucket.push(dir);
                    self.deferred_count = self.deferred_count.saturating_add(1);
                }
            }
        }
        if self.deferred_count >= fs.sync_batch_limit().min(GENERATION_DIR_SYNC_BATCH) {
            self.flush(fs)?;
        }
        for part in parts.iter().skip(kept) {
            let parent = self.held.last().map_or(root, |(_, dir)| dir);
            let made = building(fs, parent, &Name::new(*part)?, SHARED)?;
            self.held.push(((*part).to_owned(), made));
        }
        Ok(self.held.last().map(|(_, dir)| dir))
    }

    fn flush<F: Fs<Dir = D>>(&mut self, fs: &F) -> io::Result<()> {
        for bucket in self.deferred.iter_mut().rev() {
            if bucket.is_empty() {
                continue;
            }
            let refs: Vec<&D> = bucket.iter().collect();
            fs.sync_dirs(&refs)?;
            bucket.clear();
        }
        self.deferred_count = 0;
        Ok(())
    }
}
