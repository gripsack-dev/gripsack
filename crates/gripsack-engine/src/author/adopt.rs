//! Spec: docs/spec/authoring.md
//!
//! `grip adopt PATH` driver (`#487`): observes live regular files in `$HOME`
//! through `FsRead` without following symlinks, calls
//! [`gripsack_kernel::adopt::decide`], validates every file and re-checks the
//! augmented [`gripsack_manifest::home::home_plan`] before the first write,
//! and writes ONLY inside the home workspace (`home/` or `home.ENV/`, plus
//! the entry `--copy`, `--seed`, `--block` or `--patch` asks for in
//! `gripsack.toml`, and for `--patch` `files/`). Never writes `$HOME`
//! or `$GRIPSACK_HOME` (`ADOPT-4`, `ADOPT-5`).

mod discover;
mod observe;
mod part;
mod plan;
mod write;

use super::paths::{resolve_target_path, strip_under_home};
use crate::deploy;
use crate::deploy::stage;
use crate::lock::driver;
use crate::port::{Fs, FsRead, Host, Locks, Name};
use crate::store::Sha256;
use crate::workspace::{self, MANIFEST, Workspace};
use discover::collect_home_targets;
use gripsack_kernel::deploy::{Entry, Mode};
use gripsack_manifest::diag::{
    Code, CommandCode, DeployCode, Diagnostic, Report, Sources, WorkspaceCode, did_you_mean,
};
use gripsack_manifest::document::KeyPath;
use gripsack_manifest::edit::{self, FileValue};
use gripsack_manifest::home::{self, Leaf};
use gripsack_manifest::names::{Destination, EnvName, Glob};
use plan::{Deciding, PlannedWrite};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use write::write_workspace_file;

/// Summary of what [`adopt`] wrote (or found already met).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdoptOutcome {
    /// Files copied into new workspace paths (`home/P` or `home.ENV/P`).
    pub copied: usize,
    /// Existing workspace source files overwritten with drifted live bytes.
    pub overwritten: usize,
    /// Destinations already satisfied or matching the workspace file.
    pub unchanged: usize,
    /// Files skipped because `[home] exclude` or `[files] exclude` leaves them out.
    pub left_out: usize,
    /// Adopted files that will deploy as `link`.
    pub will_link: usize,
    /// Adopted files that will deploy as `copy`.
    pub will_copy: usize,
    /// Adopted seeds, blocks and patches: the next apply writes nothing there.
    pub will_stay: usize,
    /// Display prefix of where files were copied (e.g. `home/.config/helix`).
    pub target_prefix: String,
    /// Whether `gripsack.toml` was edited (for a mode asked for).
    pub wrote_manifest: bool,
}

/// Request parameters for [`adopt`].
pub struct AdoptRequest<'a> {
    pub start: &'a Path,
    pub raw_path: &'a Path,
    pub env: Option<&'a EnvName>,
    /// The mode asked for; without one a new file is linked, and one that is
    /// planned keeps its mode.
    pub mode: Option<AdoptMode>,
}

/// How an adopted file is to be deployed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdoptMode {
    Copy,
    Seed,
    /// The lines between Gripsack's markers.
    Block,
    /// These keys.
    Patch(Vec<KeyPath>),
}

impl AdoptMode {
    fn keys(&self) -> &[KeyPath] {
        match self {
            AdoptMode::Patch(keys) => keys,
            AdoptMode::Copy | AdoptMode::Seed | AdoptMode::Block => &[],
        }
    }
}

/// Copy one regular file or directory tree from `$HOME` into the home workspace
/// (`home/` or `home.ENV/`), validating every file before writing a single byte.
/// Never writes `$HOME` or `$GRIPSACK_HOME`.
///
/// # Errors
///
/// `E0707` (`AdoptRefused`), `E0708` (`AdoptConflict`), `E0402` (unknown `-e ENV`),
/// `E0706` (uneditable `[files]` table for an entry), or any manifest/home-plan/IO error.
pub fn adopt<F: Fs, L: Locks>(
    fs: &F,
    ws: &Workspace<F::Dir>,
    host: &Host,
    state_path: Option<&Path>,
    locks: Option<&L>,
    req: &AdoptRequest<'_>,
    sources: &mut Sources,
) -> Result<AdoptOutcome, Report> {
    let start = req.start;
    let home_dir = home_dir(host)?;

    let abs_path = resolve_target_path(req.raw_path, start, &home_dir);
    let rel_under_home =
        strip_under_home(fs, &abs_path, &home_dir).ok_or_else(|| outside_home(&abs_path))?;

    let (_ws_guard, _life_guard) = guards(fs, ws, state_path, locks)?;

    let loaded = driver::load(fs, ws, start, sources)?;
    declared(&loaded, req.env)?;

    // Current generation slots (read-only through `FsRead`).
    let current_slots = read_current_slots(fs, state_path)?;
    let listing = stage::listing(fs, &ws.path, &loaded.manifest).map_err(|error| {
        Report::one(Diagnostic::new(
            Code::Workspace(WorkspaceCode::NoWorkspace),
            format!("cannot read workspace files: {error}"),
        ))
    })?;
    let plan = home::home_plan(&loaded.manifest, &loaded.lock, req.env, &listing)?;
    let planned_by_dest: BTreeMap<&str, &home::DestinationPlan> = plan
        .destinations
        .iter()
        .map(|dp| (dp.destination.as_str(), dp))
        .collect();

    // Combined exclude globs: `[home] exclude` + `[files] exclude` (#713).
    let excludes: Vec<Glob> = loaded
        .manifest
        .home()
        .exclude
        .iter()
        .chain(loaded.manifest.files_exclude().iter())
        .map(|g| g.value.clone())
        .collect();

    // Discover candidate files in `$HOME` without following symlinks at target or below.
    let mut candidates: Vec<(String, PathBuf)> = Vec::new();
    let mut left_out = 0usize;
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    collect_home_targets(
        fs,
        &abs_path,
        &rel_under_home,
        &excludes,
        &planned_by_dest,
        &mut candidates,
        &mut left_out,
        &mut diagnostics,
    );
    if let Some(report) = Report::in_order(diagnostics) {
        return Err(report);
    }

    let layer_prefix = match req.env {
        None => home::HOME_TREE.to_owned(),
        Some(env_name) => format!("{}.{env_name}", home::HOME_TREE),
    };
    let layer_suffix = layer_prefix
        .strip_prefix(home::HOME_TREE)
        .unwrap_or_default();
    if matches!(req.mode, Some(AdoptMode::Patch(_)))
        && !matches!(candidates.as_slice(), [(rel, _)] if *rel == rel_under_home)
    {
        return Err(Report::one(
            Diagnostic::new(
                Code::Command(CommandCode::AdoptRefused),
                format!("`~/{rel_under_home}` is not one file, and keys are those of one"),
            )
            .help("adopt the keys of one file at a time"),
        ));
    }

    let writes = Deciding {
        fs,
        ws,
        state_path,
        planned_by_dest,
        current_slots,
        layer_prefix: &layer_prefix,
        layer_suffix,
        mode: req.mode.as_ref(),
    }
    .writes(&candidates)?;

    let target_prefix = match writes.planned.as_slice() {
        [one] => one.ws_rel.to_string(),
        _ => format!("{layer_prefix}/{rel_under_home}"),
    };

    // Prepare optional manifest edit for the entries asked for BEFORE the first write.
    let manifest_edit = rule_edit(&loaded, req.env, &writes.planned)?;

    // Pure pre-write `home_plan` validation over the augmented listing (`E0106`, `E0128`, `E0129`).
    let check_manifest = match &manifest_edit {
        Some(ed) if ed.changed => {
            let shown = workspace::shown(&ws.path, start, MANIFEST);
            let id = sources.add(shown, ed.text.as_str());
            gripsack_manifest::read(id, &ed.text)?
        }
        _ => loaded.manifest.clone(),
    };
    let mut augmented = listing;
    if let Some(env_name) = req.env {
        augmented.home_dir(format!("{}.{env_name}", home::HOME_TREE).into_bytes());
    }
    for write in &writes.planned {
        augmented.leaf(
            write.ws_rel.as_str().as_bytes().to_vec(),
            Leaf::File {
                executable: write.executable,
            },
        );
    }
    home::home_plan(&check_manifest, &loaded.lock, req.env, &augmented)?;

    // All validation passed: now perform writes ONLY inside `&ws.dir`.
    let mut outcome = AdoptOutcome {
        copied: 0,
        overwritten: 0,
        unchanged: writes.unchanged,
        left_out,
        will_link: 0,
        will_copy: 0,
        will_stay: 0,
        target_prefix,
        wrote_manifest: false,
    };
    write_files(fs, ws, &writes.planned, &mut outcome)?;

    if let Some(ed) = manifest_edit
        && ed.changed
    {
        super::write_manifest(fs, &ws.dir, &ws.path, &ed.text)?;
        outcome.wrote_manifest = true;
    }

    Ok(outcome)
}

/// `$HOME`, absolute.
fn home_dir(host: &Host) -> Result<PathBuf, Report> {
    host.var("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| {
            Report::one(
                Diagnostic::new(
                    Code::Deploy(DeployCode::StateDirectory),
                    "cannot resolve `~`: `HOME` is not set to an absolute path",
                )
                .help("set `HOME` to an absolute directory path"),
            )
        })
}

fn outside_home(abs_path: &Path) -> Report {
    let abs_display = abs_path.display();
    let leaf = abs_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    Report::one(
        Diagnostic::new(
            Code::Command(CommandCode::AdoptRefused),
            format!("`{abs_display}` is outside `~` and cannot be adopted into `home/`"),
        )
        .help(format!(
            "copy it into the workspace and add `\"{abs_display}\" = {{ link = \"files/{leaf}\" }}` under `[files]`"
        )),
    )
}

/// The workspace lock and the lifecycle lock, where each was taken.
type Guards<G> = (Option<G>, Option<G>);

/// Acquire workspace lock (exclusive) and lifecycle lock (shared) when the
/// lock files already exist in `$GRIPSACK_HOME/locks/`, so `adopt` serializes
/// against active `lock`/`apply` without creating files inside `$GRIPSACK_HOME`
/// (`ADOPT-5`).
fn guards<F: FsRead, L: Locks>(
    fs: &F,
    ws: &Workspace<F::Dir>,
    state_path: Option<&Path>,
    locks: Option<&L>,
) -> Result<Guards<L::Guard>, Report> {
    let (Some(sp), Some(l)) = (state_path, locks) else {
        return Ok((None, None));
    };
    let ws_hash = Sha256::of(ws.path.as_os_str().as_encoded_bytes()).to_string();
    let ws_lock_name = format!("workspace-{}", ws_hash.get(..16).unwrap_or(&ws_hash));
    let ws_guard = if stage::there(fs, &sp.join("locks").join(&ws_lock_name)).unwrap_or(false) {
        Some(driver::lock_workspace(&ws.path, sp, l)?)
    } else {
        None
    };
    let life_guard = if stage::there(fs, &sp.join("locks/lifecycle")).unwrap_or(false) {
        let g = Name::new("lifecycle")
            .map_err(io::Error::from)
            .and_then(|name| l.shared(&name))
            .map_err(|error| {
                Report::one(
                    Diagnostic::new(
                        Code::Deploy(DeployCode::StateDirectory),
                        format!("the lifecycle lock cannot be taken: {error}"),
                    )
                    .help("check the state directory's mode and run the command again"),
                )
            })?;
        Some(g)
    } else {
        None
    };
    Ok((ws_guard, life_guard))
}

/// `E0402`: `-e` names an environment the file declares.
fn declared(loaded: &driver::Loaded, env: Option<&EnvName>) -> Result<(), Report> {
    if let Some(env_name) = env
        && !loaded.manifest.environments().contains_key(env_name)
    {
        let declared: Vec<&str> = loaded
            .manifest
            .environments()
            .keys()
            .map(|k| k.as_str())
            .collect();
        let help = match did_you_mean(env_name.as_str(), declared.iter().copied()) {
            Some(suggestion) => format!("did you mean `{suggestion}`?"),
            None if declared.is_empty() => {
                "the file has only the `default` environment; declare `[environments.NAME]` first"
                    .to_owned()
            }
            None => {
                let listed: Vec<String> = declared.iter().map(|n| format!("`{n}`")).collect();
                format!("the file has `default`, {}", listed.join(", "))
            }
        };
        return Err(Report::one(
            Diagnostic::new(
                Code::Workspace(WorkspaceCode::NoSuchEnvironment),
                format!("unknown environment `{env_name}`"),
            )
            .help(help),
        ));
    }
    Ok(())
}

/// The manifest with an entry for each adopted file that needs one.
fn rule_edit(
    loaded: &driver::Loaded,
    env: Option<&EnvName>,
    planned: &[PlannedWrite],
) -> Result<Option<edit::FileEdit>, Report> {
    let rules: Vec<(Destination, FileValue)> = planned
        .iter()
        .filter_map(|w| Some((w.dest.clone(), w.rule.clone()?)))
        .collect();
    if rules.is_empty() {
        return Ok(None);
    }
    Ok(Some(edit::add_file_rules(
        loaded.manifest_file,
        &loaded.manifest_text,
        env,
        &rules,
    )?))
}

/// Write each planned file, counting what was written.
fn write_files<F: Fs>(
    fs: &F,
    ws: &Workspace<F::Dir>,
    planned: &[PlannedWrite],
    outcome: &mut AdoptOutcome,
) -> Result<(), Report> {
    for write in planned {
        write_workspace_file(
            fs,
            &ws.dir,
            &ws.path,
            &write.ws_rel,
            &write.bytes,
            write.executable,
            write.overwrite,
        )?;
        if write.overwrite {
            outcome.overwritten = outcome.overwritten.saturating_add(1);
        } else {
            outcome.copied = outcome.copied.saturating_add(1);
        }
        let counted = match write.mode {
            Mode::Link => &mut outcome.will_link,
            Mode::Copy => &mut outcome.will_copy,
            Mode::Seed | Mode::Block | Mode::Patch | Mode::Absent => &mut outcome.will_stay,
        };
        *counted = counted.saturating_add(1);
    }
    Ok(())
}

fn read_current_slots<F: FsRead>(
    fs: &F,
    state_path: Option<&Path>,
) -> Result<BTreeMap<String, Entry>, Report> {
    let Some(state_path) = state_path else {
        return Ok(BTreeMap::new());
    };
    let current = match deploy::current(fs, state_path) {
        Ok(c) => c,
        Err(deploy::DeployError::Io(err)) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => {
            return Err(Report::one(Diagnostic::new(
                Code::Deploy(DeployCode::StateDirectory),
                format!("cannot read current generation: {err}"),
            )));
        }
    };
    let mut map = BTreeMap::new();
    if let Some((_, generation)) = current {
        for slot in &generation.slots {
            map.insert(slot.destination.clone(), slot.entry());
        }
    }
    Ok(map)
}
