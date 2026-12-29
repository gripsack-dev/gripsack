//! Spec: docs/spec/authoring.md
//!
//! `grip adopt PATH` driver (`#487`): observes live regular files in `$HOME`
//! through `FsRead` without following symlinks, calls
//! [`gripsack_kernel::adopt::decide`], validates every file and re-checks the
//! augmented [`gripsack_manifest::home::home_plan`] before the first write,
//! and writes ONLY inside the home workspace (`home/` or `home.ENV/`, plus
//! `"~/P" = "copy"` in `gripsack.toml` under `--copy`). Never writes `$HOME`
//! or `$GRIPSACK_HOME` (`ADOPT-4`, `ADOPT-5`).

use crate::deploy;
use crate::deploy::generation::digest as kernel_digest;
use crate::deploy::observe;
use crate::deploy::stage;
use crate::lock::driver;
use crate::port::{Fs, FsRead, Host, Locks, Name, ObjectKind, Permissions};
use crate::store::Sha256;
use crate::store::tree::Node;
use crate::workspace::{self, MANIFEST, Workspace};
use gripsack_kernel::adopt::{self as kernel, Adopt, Source, Want, Why};
use gripsack_kernel::deploy::{Entry, Live, Mode as KernelMode};
use gripsack_manifest::diag::{Code, Diagnostic, Report, Sources, did_you_mean};
use gripsack_manifest::edit;
use gripsack_manifest::home::{self, Content, Leaf, Mode as HomeMode};
use gripsack_manifest::names::{Destination, EnvName, Glob, RelPath};
use std::collections::BTreeMap;
use std::io;
use std::path::{Component, Path, PathBuf};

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
    /// Display prefix of where files were copied (e.g. `home/.config/helix`).
    pub target_prefix: String,
    /// Whether `gripsack.toml` was edited (for `--copy`).
    pub wrote_manifest: bool,
}

/// Request parameters for [`adopt`].
pub struct AdoptRequest<'a> {
    pub start: &'a Path,
    pub raw_path: &'a Path,
    pub env: Option<&'a EnvName>,
    pub copy_mode: bool,
}

struct PlannedWrite {
    dest: Destination,
    ws_rel: RelPath,
    bytes: Vec<u8>,
    executable: bool,
    overwrite: bool,
    add_copy_rule: bool,
    will_copy: bool,
}

/// Copy one regular file or directory tree from `$HOME` into the home workspace
/// (`home/` or `home.ENV/`), validating every file before writing a single byte.
/// Never writes `$HOME` or `$GRIPSACK_HOME`.
///
/// # Errors
///
/// `E0707` (`AdoptRefused`), `E0708` (`AdoptConflict`), `E0402` (unknown `-e ENV`),
/// `E0706` (uneditable `[files]` table for `--copy`), or any manifest/home-plan/IO error.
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
    let home_dir = host
        .var("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| {
            Report::one(
                Diagnostic::new(
                    Code::StateDirectory,
                    "cannot resolve `~`: `HOME` is not set to an absolute path",
                )
                .help("set `HOME` to an absolute directory path"),
            )
        })?;

    let abs_path = resolve_target_path(req.raw_path, start, &home_dir);
    let rel_under_home = strip_under_home(fs, &abs_path, &home_dir).ok_or_else(|| {
        let abs_display = abs_path.display();
        let leaf = abs_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file");
        Report::one(
            Diagnostic::new(
                Code::AdoptRefused,
                format!("`{abs_display}` is outside `~` and cannot be adopted into `home/`"),
            )
            .help(format!(
                "copy it into the workspace and add `\"{abs_display}\" = {{ link = \"files/{leaf}\" }}` under `[files]`"
            )),
        )
    })?;

    // Acquire workspace lock (exclusive) and lifecycle lock (shared) when the
    // lock files already exist in `$GRIPSACK_HOME/locks/`, so `adopt` serializes
    // against active `lock`/`apply` without creating files inside `$GRIPSACK_HOME`
    // (`ADOPT-5`).
    let (_ws_guard, _life_guard) = match (state_path, locks) {
        (Some(sp), Some(l)) => {
            let ws_hash = Sha256::of(ws.path.as_os_str().as_encoded_bytes()).to_string();
            let ws_lock_name = format!("workspace-{}", ws_hash.get(..16).unwrap_or(&ws_hash));
            let ws_guard =
                if stage::there(fs, &sp.join("locks").join(&ws_lock_name)).unwrap_or(false) {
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
                                Code::StateDirectory,
                                format!("the lifecycle lock cannot be taken: {error}"),
                            )
                            .help("check the state directory's mode and run the command again"),
                        )
                    })?;
                Some(g)
            } else {
                None
            };
            (ws_guard, life_guard)
        }
        _ => (None, None),
    };

    let loaded = driver::load(fs, ws, start, sources)?;
    if let Some(env_name) = req.env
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
                Code::NoSuchEnvironment,
                format!("unknown environment `{env_name}`"),
            )
            .help(help),
        ));
    }

    // Current generation slots (read-only through `FsRead`).
    let current_slots = read_current_slots(fs, state_path)?;
    let listing = stage::listing(fs, &ws.path, &loaded.manifest).map_err(|error| {
        Report::one(Diagnostic::new(
            Code::NoWorkspace,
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
    let target_prefix = format!("{layer_prefix}/{rel_under_home}");

    let mut planned_writes: Vec<PlannedWrite> = Vec::new();
    let mut unchanged = 0usize;
    let mut diagnostics: Vec<Diagnostic> = Vec::new();

    for (rel, full_path) in &candidates {
        let dest_str = format!("~/{rel}");
        let dest = match Destination::new(&dest_str) {
            Ok(d) => d,
            Err(why) => {
                diagnostics.push(
                    Diagnostic::new(
                        Code::AdoptRefused,
                        format!("`{dest_str}` is not a valid destination: {}", why.0),
                    )
                    .help("rename the file so its path is a valid destination under `~/`"),
                );
                continue;
            }
        };

        // Determine planned mode and workspace source path.
        let (planned_mode, ws_rel) = match planned_by_dest.get(dest.as_str()) {
            Some(dp) => match &dp.content {
                Content::File { path, .. } => {
                    let km = match dp.mode {
                        HomeMode::Link => KernelMode::Link,
                        HomeMode::Copy => KernelMode::Copy,
                        HomeMode::Block => KernelMode::Block,
                    };
                    (Some(km), path.clone())
                }
                Content::Tool { .. }
                | Content::External { .. }
                | Content::Launcher { .. }
                | Content::WholeTree { .. } => {
                    diagnostics.push(
                        Diagnostic::new(
                            Code::AdoptRefused,
                            format!(
                                "`{dest}` is managed as a command, tool, or external link and cannot be adopted"
                            ),
                        )
                        .help("only workspace files can be adopted; edit `gripsack.toml` instead"),
                    );
                    continue;
                }
            },
            None => {
                let target_rel = format!("{layer_prefix}/{rel}");
                match RelPath::new(&target_rel) {
                    Ok(p) => (None, p),
                    Err(why) => {
                        diagnostics.push(Diagnostic::new(
                            Code::AdoptRefused,
                            format!("`{target_rel}` is not a valid workspace path: {}", why.0),
                        ));
                        continue;
                    }
                }
            }
        };

        // Observe live object (without following symlink at leaf).
        let (live, raw_file) = match observe_live_target(fs, full_path, &dest, state_path) {
            Ok(v) => v,
            Err(diag) => {
                diagnostics.push(diag);
                continue;
            }
        };

        let current_entry = current_slots.get(dest.as_str());
        let source = observe_workspace_source(fs, &ws.dir, &ws_rel, raw_file.as_ref());
        let want = match planned_mode {
            Some(KernelMode::Copy) => Want::Copy,
            Some(KernelMode::Link) | None => {
                if req.copy_mode {
                    Want::Copy
                } else {
                    Want::Link
                }
            }
            Some(KernelMode::Block) => Want::Link,
        };

        match kernel::decide(planned_mode, current_entry, &live, source, want) {
            Adopt::Nothing => {
                unchanged = unchanged.saturating_add(1);
            }
            Adopt::CopyIn => {
                if let Some((bytes, executable, _perm)) = raw_file {
                    let will_copy = req.copy_mode || matches!(planned_mode, Some(KernelMode::Copy));
                    planned_writes.push(PlannedWrite {
                        dest,
                        ws_rel,
                        bytes,
                        executable,
                        overwrite: false,
                        add_copy_rule: req.copy_mode && planned_mode.is_none(),
                        will_copy,
                    });
                }
            }
            Adopt::Overwrite => {
                if let Some((bytes, executable, _perm)) = raw_file {
                    let will_copy = req.copy_mode || matches!(planned_mode, Some(KernelMode::Copy));
                    planned_writes.push(PlannedWrite {
                        dest,
                        ws_rel,
                        bytes,
                        executable,
                        overwrite: true,
                        add_copy_rule: false,
                        will_copy,
                    });
                }
            }
            Adopt::Refuse(why) => {
                diagnostics.push(refusal_diagnostic(
                    why,
                    &dest,
                    &ws_rel,
                    raw_file.as_ref().map(|(_, _, p)| *p),
                ));
            }
        }
    }

    if let Some(report) = Report::in_order(diagnostics) {
        return Err(report);
    }

    // Prepare optional manifest edit for `--copy` rules BEFORE the first write.
    let copy_rules: Vec<(Destination, &str)> = planned_writes
        .iter()
        .filter(|w| w.add_copy_rule)
        .map(|w| (w.dest.clone(), "copy"))
        .collect();
    let manifest_edit = if copy_rules.is_empty() {
        None
    } else {
        let ed = edit::add_file_rules(
            loaded.manifest_file,
            &loaded.manifest_text,
            req.env,
            &copy_rules,
        )?;
        Some(ed)
    };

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
    for write in &planned_writes {
        augmented.leaf(
            write.ws_rel.as_str().as_bytes().to_vec(),
            Leaf::File {
                executable: write.executable,
            },
        );
    }
    home::home_plan(&check_manifest, &loaded.lock, req.env, &augmented)?;

    // All validation passed: now perform writes ONLY inside `&ws.dir`.
    let mut copied = 0usize;
    let mut overwritten = 0usize;
    let mut will_link = 0usize;
    let mut will_copy = 0usize;

    for write in &planned_writes {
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
            overwritten = overwritten.saturating_add(1);
        } else {
            copied = copied.saturating_add(1);
        }
        if write.will_copy {
            will_copy = will_copy.saturating_add(1);
        } else {
            will_link = will_link.saturating_add(1);
        }
    }

    let mut wrote_manifest = false;
    if let Some(ed) = manifest_edit
        && ed.changed
    {
        super::write_manifest(fs, &ws.dir, &ws.path, &ed.text)?;
        wrote_manifest = true;
    }

    Ok(AdoptOutcome {
        copied,
        overwritten,
        unchanged,
        left_out,
        will_link,
        will_copy,
        target_prefix,
        wrote_manifest,
    })
}

fn refusal_diagnostic(
    why: Why,
    dest: &Destination,
    ws_rel: &RelPath,
    perm: Option<u16>,
) -> Diagnostic {
    match why {
        Why::Missing => Diagnostic::new(Code::AdoptRefused, format!("`{dest}` does not exist"))
            .help("pass the path of an existing file or directory under `~`"),
        Why::NotAFile => Diagnostic::new(
            Code::AdoptRefused,
            format!("`{dest}` is not a regular file"),
        )
        .help("adopt regular files directly, or declare symlinks explicitly in `[files]`"),
        Why::Private => {
            let mode_text = perm.map_or_else(String::new, |p| format!(" (mode `{p:04o}`)"));
            Diagnostic::new(
                Code::AdoptRefused,
                format!(
                    "`{dest}` is private{mode_text} and cannot be linked through the shared store"
                ),
            )
            .help(format!("run `grip adopt --copy {dest}`"))
        }
        Why::SourceDiffers => Diagnostic::new(
            Code::AdoptConflict,
            format!(
                "`{ws_rel}` already exists in the workspace with different content from `{dest}`"
            ),
        )
        .help(format!(
            "compare `{ws_rel}` and `{dest}`, then remove or update `{ws_rel}` before adopting"
        )),
        Why::NotWorkspace => Diagnostic::new(
            Code::AdoptRefused,
            format!("`{dest}` is a `block` destination and cannot be adopted"),
        )
        .help("edit the block's workspace source file by hand"),
    }
}

fn resolve_target_path(raw: &Path, start: &Path, home: &Path) -> PathBuf {
    let expanded = if let Ok(rest) = raw.strip_prefix("~") {
        if rest.as_os_str().is_empty() {
            home.to_path_buf()
        } else {
            home.join(rest)
        }
    } else if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        start.join(raw)
    };
    normalize_lexical(&expanded)
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(part) => out.push(part),
        }
    }
    out
}

/// Strip `$HOME/` (or its physical path) from `abs_path`, returning the
/// `/`-separated relative path strictly below `$HOME`.
fn strip_under_home<F: FsRead>(fs: &F, abs_path: &Path, home: &Path) -> Option<String> {
    let rel = abs_path.strip_prefix(home).ok().or_else(|| {
        let phys_home = workspace::physical_path(fs, home)?;
        abs_path.strip_prefix(&phys_home).ok()
    })?;
    if rel.as_os_str().is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(p) => parts.push(p.to_str()?),
            Component::RootDir
            | Component::CurDir
            | Component::ParentDir
            | Component::Prefix(_) => {
                return None;
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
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
                Code::StateDirectory,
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

#[expect(
    clippy::too_many_arguments,
    reason = "recursive home walk gathers candidates, excludes, and refusal diagnostics together"
)]
fn collect_home_targets<F: FsRead>(
    fs: &F,
    abs_path: &Path,
    rel: &str,
    excludes: &[Glob],
    planned_by_dest: &BTreeMap<&str, &home::DestinationPlan>,
    candidates: &mut Vec<(String, PathBuf)>,
    left_out: &mut usize,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let (Some(parent), Some(leaf)) = (abs_path.parent(), abs_path.file_name()) else {
        diagnostics.push(Diagnostic::new(
            Code::AdoptRefused,
            format!("`{}` cannot be adopted", abs_path.display()),
        ));
        return;
    };
    let Ok(leaf_name) = Name::new(leaf) else {
        diagnostics.push(Diagnostic::new(
            Code::AdoptRefused,
            format!("`{}` has an invalid file name", abs_path.display()),
        ));
        return;
    };
    let parent_dir = match workspace::reach(fs, parent) {
        Ok(mut reached) => match reached.dirs.pop() {
            Some(d) => d,
            None => {
                diagnostics.push(
                    Diagnostic::new(Code::AdoptRefused, format!("`~/{rel}` does not exist"))
                        .help("pass the path of an existing file or directory under `~`"),
                );
                return;
            }
        },
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            diagnostics.push(
                Diagnostic::new(Code::AdoptRefused, format!("`~/{rel}` does not exist"))
                    .help("pass the path of an existing file or directory under `~`"),
            );
            return;
        }
        Err(err) => {
            diagnostics.push(Diagnostic::new(
                Code::AdoptRefused,
                format!("cannot inspect `~/{rel}`: {err}"),
            ));
            return;
        }
    };
    let meta = match fs.metadata(&parent_dir, &leaf_name) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            diagnostics.push(
                Diagnostic::new(Code::AdoptRefused, format!("`~/{rel}` does not exist"))
                    .help("pass the path of an existing file or directory under `~`"),
            );
            return;
        }
        Err(err) => {
            diagnostics.push(Diagnostic::new(
                Code::AdoptRefused,
                format!("cannot inspect `~/{rel}`: {err}"),
            ));
            return;
        }
    };
    let dest_key = format!("~/{rel}");
    match meta.kind {
        ObjectKind::File => {
            if !planned_by_dest.contains_key(dest_key.as_str()) && home::is_excluded(excludes, rel)
            {
                *left_out = left_out.saturating_add(1);
            } else {
                candidates.push((rel.to_owned(), abs_path.to_path_buf()));
            }
        }
        ObjectKind::Symlink => {
            // If it is already a managed destination, pass it through so `adopt::decide`
            // can classify `Live::Stable` as `Nothing` (already met)!
            if planned_by_dest.contains_key(dest_key.as_str()) {
                candidates.push((rel.to_owned(), abs_path.to_path_buf()));
            } else {
                diagnostics.push(symlink_refusal(fs, &parent_dir, &leaf_name, &dest_key));
            }
        }
        ObjectKind::Other => {
            diagnostics.push(
                Diagnostic::new(
                    Code::AdoptRefused,
                    format!("`{dest_key}` is a special file and cannot be adopted"),
                )
                .help("only regular files can be adopted"),
            );
        }
        ObjectKind::Dir => {
            let dir = match fs.open_dir(&parent_dir, &leaf_name) {
                Ok(d) => d,
                Err(err) => {
                    diagnostics.push(Diagnostic::new(
                        Code::AdoptRefused,
                        format!("cannot read directory `{dest_key}`: {err}"),
                    ));
                    return;
                }
            };
            walk_home_dir(
                fs,
                &dir,
                abs_path,
                rel,
                excludes,
                planned_by_dest,
                candidates,
                left_out,
                diagnostics,
            );
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "recursive home directory walk tracks excludes, candidates, and diagnostics"
)]
fn walk_home_dir<F: FsRead>(
    fs: &F,
    dir: &F::Dir,
    abs_dir: &Path,
    rel_dir: &str,
    excludes: &[Glob],
    planned_by_dest: &BTreeMap<&str, &home::DestinationPlan>,
    candidates: &mut Vec<(String, PathBuf)>,
    left_out: &mut usize,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut names = match fs.read_dir(dir) {
        Ok(n) => n,
        Err(err) => {
            diagnostics.push(Diagnostic::new(
                Code::AdoptRefused,
                format!("cannot read directory `~/{rel_dir}`: {err}"),
            ));
            return;
        }
    };
    names.sort();
    for name in names {
        let Some(text) = name.as_os_str().to_str() else {
            diagnostics.push(Diagnostic::new(
                Code::AdoptRefused,
                format!("non-UTF-8 entry inside `~/{rel_dir}` cannot be adopted"),
            ));
            continue;
        };
        let child_rel = format!("{rel_dir}/{text}");
        let child_abs = abs_dir.join(text);
        let child_dest = format!("~/{child_rel}");
        let meta = match fs.metadata(dir, &name) {
            Ok(m) => m,
            Err(err) => {
                diagnostics.push(Diagnostic::new(
                    Code::AdoptRefused,
                    format!("cannot inspect `{child_dest}`: {err}"),
                ));
                continue;
            }
        };
        let is_excluded = !planned_by_dest.contains_key(child_dest.as_str())
            && home::is_excluded(excludes, &child_rel);
        match meta.kind {
            ObjectKind::Dir => {
                if is_excluded {
                    continue;
                }
                match fs.open_dir(dir, &name) {
                    Ok(sub) => walk_home_dir(
                        fs,
                        &sub,
                        &child_abs,
                        &child_rel,
                        excludes,
                        planned_by_dest,
                        candidates,
                        left_out,
                        diagnostics,
                    ),
                    Err(err) => diagnostics.push(Diagnostic::new(
                        Code::AdoptRefused,
                        format!("cannot read directory `{child_dest}`: {err}"),
                    )),
                }
            }
            ObjectKind::File => {
                if is_excluded {
                    *left_out = left_out.saturating_add(1);
                } else {
                    candidates.push((child_rel, child_abs));
                }
            }
            ObjectKind::Symlink => {
                if is_excluded {
                    *left_out = left_out.saturating_add(1);
                } else if planned_by_dest.contains_key(child_dest.as_str()) {
                    candidates.push((child_rel, child_abs));
                } else {
                    diagnostics.push(symlink_refusal(fs, dir, &name, &child_dest));
                }
            }
            ObjectKind::Other => {
                if is_excluded {
                    *left_out = left_out.saturating_add(1);
                } else {
                    diagnostics.push(
                        Diagnostic::new(
                            Code::AdoptRefused,
                            format!("`{child_dest}` is a special file and cannot be adopted"),
                        )
                        .help("only regular files can be adopted"),
                    );
                }
            }
        }
    }
}

fn symlink_refusal<F: FsRead>(fs: &F, parent: &F::Dir, leaf: &Name, dest: &str) -> Diagnostic {
    let target = fs.read_link(parent, leaf).ok();
    let help = match target {
        Some(t) if t.is_absolute() => format!(
            "symlinks are not adopted as files; to keep an external link add `\"{dest}\" = {{ symlink = \"{}\" }}` under `[files]`",
            t.display()
        ),
        _ => "symlinks are not adopted; adopt the target regular file or create the symlink in `home/` by hand".to_owned(),
    };
    Diagnostic::new(
        Code::AdoptRefused,
        format!("`{dest}` is a symbolic link and cannot be adopted"),
    )
    .help(help)
}

/// Observe one candidate target in `$HOME` as a kernel [`Live`] plus its raw
/// `(bytes, executable, perm)` when it is a regular file.
#[expect(
    clippy::type_complexity,
    reason = "private helper returning kernel Live plus optional regular-file payload"
)]
fn observe_live_target<F: FsRead>(
    fs: &F,
    abs_path: &Path,
    dest: &Destination,
    state_path: Option<&Path>,
) -> Result<(Live, Option<(Vec<u8>, bool, u16)>), Diagnostic> {
    let (Some(parent), Some(leaf)) = (abs_path.parent(), abs_path.file_name()) else {
        return Ok((Live::Other, None));
    };
    let Ok(leaf_name) = Name::new(leaf) else {
        return Ok((Live::Other, None));
    };
    let parent_dir = workspace::reach(fs, parent)
        .ok()
        .and_then(|mut r| r.dirs.pop())
        .ok_or_else(|| Diagnostic::new(Code::AdoptRefused, format!("`{dest}` does not exist")))?;
    let meta = match fs.metadata(&parent_dir, &leaf_name) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok((Live::Absent, None)),
        Err(err) => {
            return Err(Diagnostic::new(
                Code::AdoptRefused,
                format!("cannot inspect `{dest}`: {err}"),
            ));
        }
    };
    match meta.kind {
        ObjectKind::File => {
            let (file, meta) = fs
                .open_file_with_metadata(&parent_dir, &leaf_name)
                .map_err(|err| {
                    Diagnostic::new(Code::AdoptRefused, format!("cannot read `{dest}`: {err}"))
                })?;
            let bytes = fs.read_file(&file).map_err(|err| {
                Diagnostic::new(Code::AdoptRefused, format!("cannot read `{dest}`: {err}"))
            })?;
            let executable = meta.permissions.bits() & 0o111 != 0;
            let perm = u16::try_from(meta.permissions.bits() & 0o7777).unwrap_or(0);
            let content = Sha256::of(&bytes);
            let object = kernel_digest(&observe::one(
                &leaf_name,
                Node::File {
                    executable,
                    content,
                },
            ));
            Ok((Live::Node { object, perm }, Some((bytes, executable, perm))))
        }
        ObjectKind::Symlink => {
            // Check whether it is Gripsack's stable link into `$GRIPSACK_HOME/current/home/...`.
            let target = fs.read_link(&parent_dir, &leaf_name).map_err(|err| {
                Diagnostic::new(
                    Code::AdoptRefused,
                    format!("cannot read symlink `{dest}`: {err}"),
                )
            })?;
            let is_stable = state_path.is_some_and(|sp| {
                dest.under_home()
                    .is_some_and(|rest| target == sp.join("current/home").join(rest))
            });
            if is_stable {
                Ok((Live::Stable, None))
            } else {
                Err(symlink_refusal(fs, &parent_dir, &leaf_name, dest.as_str()))
            }
        }
        ObjectKind::Dir | ObjectKind::Other => Ok((Live::Other, None)),
    }
}

/// Compare the existing workspace file at `ws_rel` (if any) against the live regular file.
fn observe_workspace_source<F: FsRead>(
    fs: &F,
    ws_dir: &F::Dir,
    ws_rel: &RelPath,
    live_file: Option<&(Vec<u8>, bool, u16)>,
) -> Source {
    let parts: Vec<&str> = ws_rel.as_str().split('/').collect();
    let Some((leaf_str, parents)) = parts.split_last() else {
        return Source::Other;
    };
    let mut current: Option<F::Dir> = None;
    for part in parents {
        let dir = current.as_ref().unwrap_or(ws_dir);
        let Ok(name) = Name::new(part) else {
            return Source::Other;
        };
        match fs.open_dir(dir, &name) {
            Ok(next) => current = Some(next),
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Source::Absent,
            Err(_) => return Source::Other,
        }
    }
    let dir = current.as_ref().unwrap_or(ws_dir);
    let Ok(leaf) = Name::new(leaf_str) else {
        return Source::Other;
    };
    let meta = match fs.metadata(dir, &leaf) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Source::Absent,
        Err(_) => return Source::Other,
    };
    if meta.kind != ObjectKind::File {
        return Source::Other;
    }
    let Some((live_bytes, live_exec, _)) = live_file else {
        return Source::Other;
    };
    let Ok(ws_bytes) = fs.read(dir, &leaf) else {
        return Source::Other;
    };
    let ws_exec = meta.permissions.bits() & 0o111 != 0;
    if ws_bytes == *live_bytes && ws_exec == *live_exec {
        Source::Same
    } else {
        Source::Other
    }
}

/// Write a single file inside the home workspace via temporary file + sync +
/// `rename_noreplace` (for `CopyIn`) or `rename` (for `Overwrite`) + sync dir.
fn write_workspace_file<F: Fs>(
    fs: &F,
    ws_dir: &F::Dir,
    ws_path: &Path,
    ws_rel: &RelPath,
    bytes: &[u8],
    executable: bool,
    overwrite: bool,
) -> Result<(), Report> {
    write_workspace_file_io(fs, ws_dir, ws_rel, bytes, executable, overwrite)
        .map_err(|err| super::write_error(ws_path, ws_rel.as_str(), &err))
}

fn write_workspace_file_io<F: Fs>(
    fs: &F,
    ws_dir: &F::Dir,
    ws_rel: &RelPath,
    bytes: &[u8],
    executable: bool,
    overwrite: bool,
) -> io::Result<()> {
    let parts: Vec<&str> = ws_rel.as_str().split('/').collect();
    let Some((leaf_str, parents)) = parts.split_last() else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty path"));
    };
    let mut current: Option<F::Dir> = None;
    for part in parents {
        let dir = current.as_ref().unwrap_or(ws_dir);
        let name = Name::new(part)?;
        match fs.open_dir(dir, &name) {
            Ok(next) => current = Some(next),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                fs.create_dir(dir, &name, Permissions::new(0o755))?;
                fs.sync_dir(dir)?;
                current = Some(fs.open_dir(dir, &name)?);
            }
            Err(err) => return Err(err),
        }
    }
    let dir = current.as_ref().unwrap_or(ws_dir);
    let leaf = Name::new(leaf_str)?;
    let tmp_name = observe::temporary(&leaf)?;
    match fs.unlink(dir, &tmp_name) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
        Ok(()) | Err(_) => {}
    }
    let mode = if executable { 0o755 } else { 0o644 };
    let mut file = fs.create_file(dir, &tmp_name, Permissions::new(mode))?;
    fs.write(&mut file, bytes)?;
    fs.set_mode(&file, Permissions::new(mode))?;
    fs.sync_file(&file)?;
    if overwrite {
        fs.rename(dir, &tmp_name, dir, &leaf)?;
    } else {
        fs.rename_noreplace(dir, &tmp_name, dir, &leaf)?;
    }
    fs.sync_dir(dir)
}
