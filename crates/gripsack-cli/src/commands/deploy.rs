//! Spec: docs/spec/deploy.md
//!
//! `grip plan`, `grip apply` and `grip rollback`, always on the home
//! workspace (docs/spec/cli.md). `plan` reads the workspace and the home and
//! performs nothing; `apply` completes the lock unless `--locked`, prepares
//! the tools, and hands the home plan to the engine, which recovers, stages,
//! commits and converges under the lifecycle lock and then runs the hooks
//! that are due; `rollback` converges to an existing generation.

use super::{Caps, Told, load, lock, not_settled, opened, selected};
use crate::exit::Outcome;
use crate::output::Output;
use crate::render;
use gripsack_engine::deploy::generation::{AtomKind, Mode};
use gripsack_engine::deploy::hooks::{self, AtomChange, DueHook, HookDueReason, Ran};
use gripsack_engine::deploy::stage::{self, Decided, Planned, Reason};
use gripsack_engine::deploy::{
    self, Applied, Consent, ConvergeReport, DeployCaps, DeployError, Drifted, Left, RestoredKind,
    Settled, Warning,
};
use gripsack_engine::env::{self, SyncCaps};
use gripsack_engine::fetch::limits::FetchLimits;
use gripsack_engine::fetch::mirrors;
use gripsack_engine::gc;
use gripsack_engine::lock::driver::{self, Request};
use gripsack_engine::port::{Clock, Fs, FsRead, Host, Locks, Name, Net, Spawn, Spool};
use gripsack_engine::state;
use gripsack_engine::store::{DAMAGED_HELP, INTERNAL_HELP, PREDATES_HELP, StoreError};
use gripsack_engine::workspace::{self, Scope, Workspace};
use gripsack_kernel::deploy::Action;
use gripsack_kernel::inputs::DiffOp;
use gripsack_kernel::mirror::Rule;
use gripsack_manifest::diag::{Code, Diagnostic, Report};
use gripsack_manifest::home::{self, HomePlan};
use gripsack_manifest::layers;
use gripsack_manifest::lock::Lock;
use gripsack_manifest::model::Manifest;
use gripsack_manifest::resolve::{self, ResolvedEnv};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The time one download may take, retries included.
const DOWNLOAD_TIME: Duration = Duration::from_secs(600);

/// What `plan`, `apply` and `rollback` are asked.
pub(super) enum Asked {
    /// `grip plan [ENV] [--check] [--rollback [N]]`.
    Plan {
        env: Option<String>,
        check: bool,
        rollback: Option<Option<u64>>,
    },
    /// `grip apply [ENV] [--take-over [PATH]...]`.
    Apply {
        env: Option<String>,
        take_over: Option<Vec<PathBuf>>,
    },
    /// `grip rollback [N]`.
    Rollback { generation: Option<u64> },
}

/// The code an engine failure names.
fn code(error: &DeployError) -> Code {
    let named = error.code();
    Code::ALL
        .iter()
        .copied()
        .find(|code| code.to_string() == named)
        .unwrap_or(Code::StateDirectory)
}

/// Why the deployment stopped.
pub(super) fn failure(error: &DeployError) -> Report {
    let owned;
    let help = match error {
        DeployError::NoEarlierGeneration => "`grip apply` makes a generation; a rollback needs two",
        DeployError::NoSuchGeneration(_) => {
            "name a generation that exists: they are numbered under `generations/` of the state directory"
        }
        DeployError::MalformedBlock(_) => {
            "repair or remove the markers of the managed block, then apply again"
        }
        DeployError::NotAFile(_) => {
            "for a non-block directory use --take-over PATH to keep a visible backup; otherwise move the object aside or remove the workspace entry"
        }
        DeployError::Inside(_) => {
            "a destination cannot be in the workspace or the state directory: change the entry"
        }
        DeployError::MissingObject { .. } => {
            "apply the workspace again to put the object back, or roll back to another generation"
        }
        DeployError::NoInterpreter { .. } => {
            "install the interpreter, or change the first line of the hook"
        }
        DeployError::ExternalTarget { .. } => {
            "name a path outside the state directory that is not the destination; for a tool of the store use `{ tool = \"NAME\" }`"
        }
        DeployError::WholeOverlap { .. } => {
            "transition through an intermediate generation that deploys neither the whole-directory link nor the nested destinations below it"
        }
        DeployError::UnsafeWholeTree { .. } => {
            "replace absolute, escaping, dangling, or cyclic symlinks inside the directory with internal relative links, or exclude them with `exclude`"
        }
        DeployError::InvalidWholePath { .. } => {
            "rename the entry to valid displayable UTF-8, or leave it out with `exclude`"
        }
        DeployError::Launcher { .. } => {
            "check that the launcher's program is an executable file and every referenced path exists inside its tool tree"
        }
        DeployError::ToolCopySource { .. } => {
            "check `path` and `exclude` on the tool entry; the tool's tree must be present and yield at least one file"
        }
        DeployError::ToolCopyClash { .. } => {
            "exclude one of the two case-colliding paths with `exclude = [...]` on the tool entry"
        }
        DeployError::EnvValue { .. } => {
            "check the tool path glob (it must match one entry) and ensure no list member contains `:`"
        }
        DeployError::State(StoreError::DamagedState) => DAMAGED_HELP,
        DeployError::State(StoreError::Predates { .. }) => PREDATES_HELP,
        DeployError::State(StoreError::Internal(_)) | DeployError::Internal(_) => INTERNAL_HELP,
        DeployError::State(state) if state.chmod().is_some() => {
            owned = super::state_help(state);
            &owned
        }
        DeployError::Io(error)
            if error
                .get_ref()
                .is_some_and(|cause| cause.is::<deploy::retained::Inspect>()) =>
        {
            "use `grip status` or `grip doctor` to inspect the paths; move the live occupant aside by hand before retrying"
        }
        DeployError::State(_) | DeployError::Halted(_) | DeployError::Io(_) => {
            "check the state directory's mode and the space left, and run the command again: it finishes what was started"
        }
    };
    Report::one(Diagnostic::new(code(error), error.to_string()).help(help))
}

/// `E0509`: the machine names no state directory or no home.
pub(super) fn no_state() -> Report {
    Report::one(
        Diagnostic::new(
            Code::StateDirectory,
            "there is no state directory: neither `GRIPSACK_HOME` nor `HOME` is an absolute path",
        )
        .help("set `GRIPSACK_HOME` to an absolute path of a directory only you can write"),
    )
}

/// `$HOME`, which every destination is under.
pub(super) fn home_of(host: &Host) -> Result<PathBuf, Report> {
    host.var("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(no_state)
}

/// The engine's failure as a report, for a `?`.
fn engine<T>(result: Result<T, DeployError>) -> Result<T, Report> {
    result.map_err(|error| failure(&error))
}

/// What a workspace that cannot be read says when its readers said nothing.
fn unreadable() -> Report {
    Report::one(Diagnostic::new(
        Code::NoWorkspace,
        "the workspace cannot be read",
    ))
}

/// Plan an already-loaded `(Manifest, Lock)` without reopening either file or
/// re-reading the current generation manifest (#864).
pub(super) fn home_plan_loaded<F: FsRead>(
    fs: &F,
    host: &Host,
    found: &Workspace<F::Dir>,
    manifest: &Manifest,
    lock: &Lock,
    named: Option<&str>,
    out: &mut Output<'_>,
) -> Result<(HomePlan, ResolvedEnv, usize), Report> {
    let environment = selected(named).map_err(Report::one)?;
    let listing = engine(stage::listing(fs, &found.path, manifest).map_err(DeployError::Io))?;
    let plan = home::home_plan(manifest, lock, environment.as_ref(), &listing)?;
    let facts = env::host_facts_for(fs, host, manifest, lock, environment.as_ref());
    let mut resolved = resolve::resolve(manifest, lock, environment.as_ref(), &facts)?;
    // The tools a `[files]` entry or a hook names are fetched too.
    resolved.tools.clone_from(&plan.tools);
    out.diagnostics(&plan.warnings);
    let keep = usize::try_from(manifest.home().effective_keep_generations()).unwrap_or(usize::MAX);
    Ok((plan, resolved, keep))
}

/// The home workspace's plan for the environment named, or the current
/// generation's, and the environment `resolve` gives for its tools. It reads
/// and writes nothing.
pub(super) fn home_plan<F: FsRead>(
    fs: &F,
    host: &Host,
    found: &Workspace<F::Dir>,
    told: &Told,
    named: Option<&str>,
    state: &Path,
    out: &mut Output<'_>,
) -> Result<(HomePlan, ResolvedEnv, usize), Report> {
    let mut diagnostics = Vec::new();
    let (manifest, lock) = load(fs, found, &told.start, out.sources(), &mut diagnostics);
    let (Some(manifest), Some(lock)) = (manifest, lock) else {
        return Err(Report::in_order(diagnostics).unwrap_or_else(unreadable));
    };
    if told.locked
        && let Some(diagnostic) = not_settled(&manifest, &lock)
    {
        return Err(Report::one(diagnostic));
    }
    // With no name, the environment of the current generation.
    let current_env = if named.is_none() {
        engine(deploy::current(fs, state))?.and_then(|(_, generation)| generation.env)
    } else {
        None
    };
    home_plan_loaded(
        fs,
        host,
        found,
        &manifest,
        &lock,
        named.or(current_env.as_deref()),
        out,
    )
}

/// The download mirrors of the environment `apply` applies, derived from an
/// already-loaded manifest without reopening the workspace (#864).
fn applied_mirrors(
    manifest: &Manifest,
    named: Option<&str>,
    current_env: Option<&str>,
) -> Vec<Rule> {
    let Ok(environment) = selected(named.or(current_env)) else {
        return Vec::new();
    };
    let folded = layers::mirrors(manifest, environment.as_ref());
    mirrors::rules(
        folded
            .iter()
            .map(|supplied| (supplied.key.as_str(), supplied.value.value.as_str())),
    )
}

/// What one destination needs, as `plan` says it.
fn line(decided: &Decided) -> Option<String> {
    let verb = match &decided.action {
        Action::Nothing if !decided.unprobed => return None,
        Action::Nothing => "leave",
        Action::Install => "install",
        Action::Displace => "replace (keeping yours)",
        Action::Remove => "remove",
        Action::Restore(_) => "put back",
        Action::Unrestored(_) => "keep what cannot go back",
        Action::Drift if !decided.managed => "refuse: foreign object stands there",
        Action::Drift if decided.link_replaced_by_file => "refuse: link replaced by a file",
        Action::Drift => "refuse: changed outside gripsack",
    };
    let mode = match decided.mode {
        Mode::Link | Mode::Whole => "link",
        Mode::Copy => "copy",
        Mode::Block => "block",
    };
    let difference = decided.modes.map_or_else(String::new, |(reads, wants)| {
        format!("; reads {reads:04o}; the entry wants {wants:04o}")
    });
    let unprobed = if decided.unprobed {
        "; apply checks whether the mode is kept"
    } else {
        ""
    };
    let verb = if decided.unprobed && decided.modes.is_some() {
        "check mode of"
    } else {
        verb
    };
    let origin = match &decided.tool_copy {
        Some(tc) => format!("{mode}, {}", tc.tool),
        None => mode.to_owned(),
    };
    Some(format!(
        "  {verb} {} ({origin}){difference}{unprobed}\n",
        decided.destination
    ))
}

/// `W0510`, `W0511`, `W0512` and the drift a convergence left.
fn reported(report: &ConvergeReport) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for warning in &report.warnings {
        out.push(match warning {
            Warning::Displaced { destination, copy } => Diagnostic::new(
                Code::KeptUnexpected,
                format!(
                    "`{destination}` held something gripsack did not expect; it is kept at `{}`",
                    copy.display()
                ),
            )
            .help("copy it back from there if you want it; `grip status` lists what is kept"),
            Warning::Unrestored { destination, copy } => Diagnostic::new(
                Code::KeptDisplaced,
                format!(
                    "what `{destination}` held before gripsack could not be put back; it is kept at `{}`",
                    copy.display()
                ),
            )
            .help("copy it back from there if you want it; `grip status` lists what is kept"),
            Warning::NoExchange { destination } => Diagnostic::new(
                Code::NoAtomicExchange,
                format!(
                    "`{destination}` is on a filesystem without atomic exchange: it was checked, then replaced"
                ),
            )
            .help("an edit made between the two steps is kept and reported"),
            // Said by [`notes`]: it is how the filesystem is, not a warning.
            Warning::NoBits { .. } | Warning::Visible { .. } => continue,
        });
    }
    for left in &report.left {
        let (destination, why) = match left {
            Left::Drift(destination) => (destination, "was changed outside gripsack"),
            Left::Raced(destination) => (destination, "changed while it was written"),
        };
        out.push(
            Diagnostic::new(
                Code::ForeignObject,
                format!("`{destination}` {why} and was left as it is"),
            )
            .help(format!(
                "`grip apply --take-over {destination}` replaces it, keeping your version"
            )),
        );
    }
    out
}

/// What a convergence found about the filesystems it wrote to.
fn notes(report: &ConvergeReport, out: &mut Output<'_>) {
    for warning in &report.warnings {
        if let Warning::NoBits { directory } = warning {
            out.say(&format!(
                "note: `{}` is on a filesystem that keeps no permission bits: its files are compared by their bytes\n",
                directory.display()
            ));
        } else if let Warning::Visible { path, archive } = warning {
            out.say(&format!(
                "Visible backup path: {} (private archive: {}; the archived and captured occupants may differ). Inspect by hand.\n",
                path.display(), archive.display()
            ));
        }
    }
}

/// One line for each destination where converge put back what had been
/// displaced (#817).
fn restored(report: &ConvergeReport, out: &mut Output<'_>) {
    for item in &report.restored {
        let verb = out.palette().good("Put back");
        match &item.kind {
            RestoredKind::File => out.say(&format!("{verb} {} (file)\n", item.destination)),
            RestoredKind::Link(target) => out.say(&format!(
                "{verb} {} (link to {})\n",
                item.destination,
                target.display()
            )),
        }
    }
}

/// Everything a convergence has to say.
pub(super) fn said(report: &ConvergeReport, out: &mut Output<'_>) {
    if !out.json() {
        restored(report, out);
        notes(report, out);
    }
    out.diagnostics(&reported(report));
}

/// `E0501` for each destination an apply would replace without consent.
fn refused(drifted: &[Drifted]) -> Report {
    let diagnostics = drifted
        .iter()
        .map(|drifted| {
            let message = if drifted.bits_only {
                format!(
                    "`{}` holds what gripsack would put there with other permission bits: only the executable or the private bit differs",
                    drifted.destination
                )
            } else {
                format!(
                    "`{}` holds something gripsack did not put there",
                    drifted.destination
                )
            };
            Diagnostic::new(Code::ForeignObject, message)
            .help(format!(
                "`grip apply --take-over {}` replaces it, keeping your version; nothing was changed",
                drifted.path.display()
            ))
        })
        .collect();
    Report::in_order(diagnostics).unwrap_or_else(unreadable)
}

/// `E0505` for each hook that failed: the generation stands.
fn hooks_failed(ran: &Ran) -> Vec<Diagnostic> {
    ran.failed
        .iter()
        .map(|failed| {
            Diagnostic::new(
                Code::HookFailed,
                format!("the hook `{}` failed: {}", failed.name, failed.why),
            )
            .help("the generation stands; the hook runs again at the next `grip apply`")
        })
        .collect()
}

/// `grip plan`, `grip apply` and `grip rollback`.
///
/// # Errors
///
/// What the readers and the lock driver refuse, a refused take-over
/// (`E0501`), what the engine refuses, and a hook that failed (`E0505`).
pub(super) fn deploy<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    told: &Told,
    asked: Asked,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let (Some(location), Some(state_locks)) = (state::location(caps.host), &caps.state) else {
        return Err(no_state());
    };
    let home = home_of(caps.host)?;
    match asked {
        Asked::Plan {
            ref env,
            check,
            rollback: Some(target),
        } => {
            let _ = (env, check);
            let lifecycle = Name::new(deploy::LIFECYCLE)
                .map_err(|error| failure(&DeployError::Io(error.into())))?;
            let made = engine(stage::there(caps.fs, &location).map_err(DeployError::Io))?;
            let held = if made {
                Some(
                    state_locks
                        .locks
                        .shared(&lifecycle)
                        .map_err(|error| failure(&DeployError::Io(error)))?,
                )
            } else {
                None
            };
            let rb = engine(stage::preview_rollback(caps.fs, &location, &home, target))?;
            drop(held);
            if out.json() {
                out.member("plan", plan_json(&rb.preview, None, Some(rb.target)));
            } else {
                rollback_planned_text(&rb, out);
            }
            Ok(Outcome::Done)
        }
        Asked::Plan {
            ref env,
            check,
            rollback: None,
        } => {
            let found = workspace::discover(caps.fs, caps.host, &told.start, Scope::Home)?;
            let (plan, _, _) = home_plan(
                caps.fs,
                caps.host,
                &found,
                told,
                env.as_deref(),
                &location,
                out,
            )?;
            let lifecycle = Name::new(deploy::LIFECYCLE)
                .map_err(|error| failure(&DeployError::Io(error.into())))?;
            // Without a state directory there is nothing to hold, and
            // taking a lock would make one: `plan` writes nothing.
            let made = engine(stage::there(caps.fs, &location).map_err(DeployError::Io))?;
            let held = if made {
                Some(
                    state_locks
                        .locks
                        .shared(&lifecycle)
                        .map_err(|error| failure(&DeployError::Io(error)))?,
                )
            } else {
                None
            };
            let planned = engine(stage::preview_plan(
                caps.fs,
                &plan,
                &location,
                &home,
                &found.path,
            ))?;
            let preview = engine(planned.preview(caps.fs, &location, &home))?;
            drop(held);
            if out.json() {
                out.member("plan", plan_json(&preview, Some(&plan), None));
            } else {
                planned_text(&preview, Some(&plan), out);
            }
            if check && !preview.nothing() {
                return Ok(Outcome::Difference);
            }
            Ok(Outcome::Done)
        }
        Asked::Apply {
            ref env,
            ref take_over,
        } => {
            let mut found = workspace::discover(caps.fs, caps.host, &told.start, told.scope)?;
            if found.kind == workspace::Kind::Project {
                super::init(caps.fs, caps.host, &found.path, true, out)?;
                found.kind = workspace::Kind::Home;
            }
            // Read the current generation environment once, only when `env` is omitted (#864).
            let current_env = if env.is_none() {
                engine(deploy::current(caps.fs, &location))?
                    .and_then(|(_, generation)| generation.env)
            } else {
                None
            };
            // Load `(Manifest, Lock)` once on a settled apply; only run `lock::complete`
            // when `!told.locked` and the lock is not already settled (#864).
            let (manifest, lock) = if told.locked {
                let mut diagnostics = Vec::new();
                let (manifest, lock) = load(
                    caps.fs,
                    &found,
                    &told.start,
                    out.sources(),
                    &mut diagnostics,
                );
                let (Some(manifest), Some(lock)) = (manifest, lock) else {
                    return Err(Report::in_order(diagnostics).unwrap_or_else(unreadable));
                };
                if let Some(diagnostic) = not_settled(&manifest, &lock) {
                    return Err(Report::one(diagnostic));
                }
                (manifest, lock)
            } else {
                let loaded = driver::load(caps.fs, &found, &told.start, out.sources())?;
                if driver::pending_in(&loaded, &Request::Complete)?.is_empty() {
                    out.diagnostics(&loaded.warnings);
                    (loaded.manifest, loaded.lock)
                } else {
                    // `apply` fetches through the mirrors of the environment it
                    // applies (docs/spec/store.md, "Download mirrors").
                    let mirrors =
                        applied_mirrors(&loaded.manifest, env.as_deref(), current_env.as_deref());
                    let completed = lock::complete(caps, &found, &told.start, Some(&mirrors), out)?;
                    (completed.manifest, completed.lock)
                }
            };
            let (plan, resolved, keep) = home_plan_loaded(
                caps.fs,
                caps.host,
                &found,
                &manifest,
                &lock,
                env.as_deref().or(current_env.as_deref()),
                out,
            )?;
            let state = env::open_state(caps.fs, &location).map_err(|error| opened(&error))?;
            // The tools the plan links to or runs.
            if !resolved.tools.is_empty() {
                out.observing(caps.clock, |progress, _| {
                    let sync = SyncCaps {
                        progress,
                        fs: caps.fs,
                        net: caps.net,
                        spool: caps.spool,
                        locks: state_locks.locks,
                        spawn: caps.spawn,
                        host: caps.host,
                        network: caps.network,
                        state: &state,
                        workspace: &found.path,
                        mirrors: &mirrors::rules(
                            plan.mirrors
                                .iter()
                                .map(|(from, to)| (from.as_str(), to.as_str())),
                        ),
                        limits: FetchLimits::default(),
                        time: DOWNLOAD_TIME,
                        helper: caps.helper,
                    };
                    env::sync(&resolved, &sync)
                })
                .map_err(|error| super::env::failure(&error))?;
            }
            let consent = match take_over {
                None => Consent::default(),
                Some(paths) => Consent {
                    all: paths.is_empty(),
                    // As written (`~/.bashrc`) and from where grip started.
                    paths: paths
                        .iter()
                        .flat_map(|path| {
                            [
                                path.to_string_lossy().into_owned(),
                                told.start.join(path).to_string_lossy().into_owned(),
                            ]
                        })
                        .collect(),
                },
            };
            let deploy_caps = DeployCaps {
                fs: caps.fs,
                spawn: caps.spawn,
                state: &state,
                host: caps.host,
                home: &home,
                workspace: &found.path,
            };
            let held = deploy::lifecycle(state_locks.locks)
                .map_err(|error| failure(&DeployError::Io(error)))?;
            let (settled, recovered) =
                engine(deploy::recover(&held, state_locks.locks, &deploy_caps))?;
            said(&recovered, out);
            let planned: Planned = engine(out.observing(caps.clock, |progress, _| {
                progress.task("home").during("plan", || {
                    stage::planned(caps.fs, &plan, &location, &home, &found.path)
                })
            }))?;
            let applied = engine(out.observing(caps.clock, |progress, _| {
                progress.task("home").during("deploy", || {
                    deploy::apply_observed(
                        &settled,
                        planned,
                        &consent,
                        &deploy_caps,
                        progress.task("home"),
                    )
                })
            }))?;
            let applied_env = resolved.label().to_owned();
            let (settled, outcome_kind, staged_num, pruned, converge_report) = match applied {
                Applied::Refused(drifted) => return Err(refused(&drifted)),
                Applied::Unchanged(settled) => (
                    settled,
                    "unchanged",
                    None,
                    Vec::new(),
                    ConvergeReport::default(),
                ),
                Applied::Drifted { settled, report } => {
                    said(&report, out);
                    (settled, "drifted", None, Vec::new(), report)
                }
                Applied::Converged {
                    settled,
                    report,
                    staged,
                } => {
                    said(&report, out);
                    if !out.json() {
                        let done = out.palette().good("Applied");
                        match (staged, settled.current()) {
                            (Some(number), _) => out.say(&format!("{done} generation {number}\n")),
                            (None, Some(number)) => {
                                out.say(&format!("{done} generation {number} again\n"));
                            }
                            (None, None) => {}
                        }
                    }
                    // Generations beyond `keep_generations` go with the same
                    // plan as `gc`'s, and no object (#438).
                    let pruned = out
                        .observing(caps.clock, |progress, _| {
                            progress
                                .task("home")
                                .during("prune", || gc::prune(&settled, keep, caps.fs, &state))
                        })
                        .map_err(|error| super::gc::failure(&error))?;
                    if !out.json() {
                        super::gc::said_pruned(&pruned, false, out);
                    }
                    (settled, "applied", staged, pruned, report)
                }
            };
            let (ran, outcome) = finish(&settled, &deploy_caps, caps.clock, out)?;
            if out.json() {
                let mut combined_restored = recovered.restored;
                combined_restored.extend(converge_report.restored);
                let mut combined_left = recovered.left;
                combined_left.extend(converge_report.left);
                out.member(
                    "apply",
                    apply_json(
                        &applied_env,
                        outcome_kind,
                        settled.current(),
                        staged_num,
                        &pruned,
                        &combined_restored,
                        &combined_left,
                        &ran,
                    ),
                );
            }
            Ok(outcome)
        }
        Asked::Rollback { generation } => {
            let state = env::open_state(caps.fs, &location).map_err(|error| opened(&error))?;
            let found = workspace::discover(caps.fs, caps.host, &told.start, Scope::Home)
                .map(|found| found.path)
                .unwrap_or_else(|_| home.clone());
            let deploy_caps = DeployCaps {
                fs: caps.fs,
                spawn: caps.spawn,
                state: &state,
                host: caps.host,
                home: &home,
                workspace: &found,
            };
            let held = deploy::lifecycle(state_locks.locks)
                .map_err(|error| failure(&DeployError::Io(error)))?;
            let (settled, recovered) =
                engine(deploy::recover(&held, state_locks.locks, &deploy_caps))?;
            said(&recovered, out);
            let converging = engine(deploy::rollback(&settled, generation, &deploy_caps))?;
            let (settled, report) = engine(deploy::converge(converging, &deploy_caps))?;
            said(&report, out);
            if !out.json()
                && let Some(number) = settled.current()
            {
                let done = out.palette().good("Rolled back");
                out.say(&format!("{done} to generation {number}\n"));
            }
            let (ran, outcome) = finish(&settled, &deploy_caps, caps.clock, out)?;
            if out.json() {
                let mut combined_restored = recovered.restored;
                combined_restored.extend(report.restored);
                let mut combined_left = recovered.left;
                combined_left.extend(report.left);
                out.member(
                    "rollback",
                    rollback_json(settled.current(), &combined_restored, &combined_left, &ran),
                );
            }
            Ok(outcome)
        }
    }
}

/// The hooks that are due, then the outcome: `E0505` when one failed.
fn finish<F: Fs, S: Spawn>(
    settled: &Settled,
    caps: &DeployCaps<'_, F, S>,
    clock: &dyn Clock,
    out: &mut Output<'_>,
) -> Result<(Ran, Outcome), Report> {
    let ran = engine(out.observing(clock, |progress, _| {
        hooks::run_due_observed(settled, caps, progress)
    }))?;
    if !out.json() {
        for name in &ran.succeeded {
            let done = out.palette().good("Ran");
            out.say(&format!("{done} hook {name}\n"));
        }
        for blocked in &ran.blocked {
            out.say(&format!(
                "Blocked hook {} (predecessor `{}` failed)\n",
                blocked.name, blocked.failed_predecessor
            ));
        }
    }
    if ran.failed.is_empty() {
        return Ok((ran, Outcome::Done));
    }
    out.diagnostics(&hooks_failed(&ran));
    Ok((ran, Outcome::HooksFailed))
}

fn restored_json(items: &[deploy::Restored]) -> String {
    let rows: Vec<String> = items
        .iter()
        .map(|item| match &item.kind {
            RestoredKind::File => format!(
                "{{\"destination\":{},\"kind\":\"file\",\"target\":null}}",
                render::quoted(&item.destination),
            ),
            RestoredKind::Link(target) => format!(
                "{{\"destination\":{},\"kind\":\"link\",\"target\":{}}}",
                render::quoted(&item.destination),
                render::quoted(&target.to_string_lossy()),
            ),
        })
        .collect();
    format!("[{}]", rows.join(","))
}

fn drifted_left_json(left: &[Left]) -> String {
    let rows: Vec<String> = left
        .iter()
        .filter_map(|item| match item {
            Left::Drift(dest) => Some(render::quoted(dest)),
            Left::Raced(_) => None,
        })
        .collect();
    format!("[{}]", rows.join(","))
}

fn hooks_ran_json(ran: &Ran) -> String {
    let succeeded: Vec<String> = ran.succeeded.iter().map(|n| render::quoted(n)).collect();
    let failed: Vec<String> = ran
        .failed
        .iter()
        .map(|f| {
            format!(
                "{{\"name\":{},\"why\":{}}}",
                render::quoted(&f.name),
                render::quoted(&f.why),
            )
        })
        .collect();
    let blocked: Vec<String> = ran
        .blocked
        .iter()
        .map(|b| {
            format!(
                "{{\"name\":{},\"failed_predecessor\":{}}}",
                render::quoted(&b.name),
                render::quoted(&b.failed_predecessor),
            )
        })
        .collect();
    format!(
        "{{\"succeeded\":[{}],\"failed\":[{}],\"blocked\":[{}]}}",
        succeeded.join(","),
        failed.join(","),
        blocked.join(","),
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "renders the flat format-1 `apply` JSON object from its computed pieces"
)]
fn apply_json(
    environment: &str,
    outcome: &str,
    generation: Option<u64>,
    staged: Option<u64>,
    pruned: &[u64],
    restored: &[deploy::Restored],
    left: &[Left],
    ran: &Ran,
) -> String {
    let opt_u64 = |n: Option<u64>| n.map_or_else(|| "null".to_owned(), |v| v.to_string());
    let pruned: Vec<String> = pruned.iter().map(ToString::to_string).collect();
    format!(
        "{{\"format\":1,\"environment\":{},\"outcome\":\"{outcome}\",\"generation\":{},\"staged\":{},\"pruned\":[{}],\"restored\":{},\"drifted\":{},\"hooks\":{}}}",
        render::quoted(environment),
        opt_u64(generation),
        opt_u64(staged),
        pruned.join(","),
        restored_json(restored),
        drifted_left_json(left),
        hooks_ran_json(ran),
    )
}

fn rollback_json(
    generation: Option<u64>,
    restored: &[deploy::Restored],
    left: &[Left],
    ran: &Ran,
) -> String {
    let gen_str = generation.map_or_else(|| "null".to_owned(), |v| v.to_string());
    format!(
        "{{\"format\":1,\"generation\":{gen_str},\"restored\":{},\"drifted\":{},\"hooks\":{}}}",
        restored_json(restored),
        drifted_left_json(left),
        hooks_ran_json(ran),
    )
}

/// The word `plan --json` gives an action (docs/spec/cli.md).
fn action_word(action: &Action) -> &'static str {
    match action {
        Action::Nothing => "nothing",
        Action::Install => "install",
        Action::Displace => "displace",
        Action::Remove => "remove",
        Action::Restore(_) => "restore",
        Action::Unrestored(_) => "unrestored",
        Action::Drift => "drift",
    }
}

/// What the workspace deploys at a destination, as `plan --json` names it.
struct Deployed {
    kind: &'static str,
    source: Option<String>,
    tool: Option<String>,
    /// An external link's target (#613); the key is left out otherwise.
    target: Option<String>,
}

/// What the workspace deploys at a destination: its kind, its source, the
/// tool it is in and an external link's target.
fn deployed(at: &home::DestinationPlan) -> Deployed {
    match &at.content {
        home::Content::File { path, leaf } => {
            let kind = match leaf {
                home::Leaf::File { executable: false } => "file",
                home::Leaf::File { executable: true } => "executable",
                home::Leaf::Link => "symlink",
            };
            Deployed {
                kind,
                source: Some(path.as_str().to_owned()),
                tool: None,
                target: None,
            }
        }
        home::Content::WholeTree { path, .. } => Deployed {
            kind: "tree",
            source: Some(path.as_str().to_owned()),
            tool: None,
            target: None,
        },
        home::Content::Tool { tool, path, .. } => {
            let inside = match path {
                home::ToolPath::Root => String::new(),
                home::ToolPath::Path(path) => path.as_str().to_owned(),
                home::ToolPath::Glob(glob) => glob.to_string(),
            };
            Deployed {
                kind: "tool",
                source: Some(inside),
                tool: Some(tool.to_string()),
                target: None,
            }
        }
        home::Content::External { target } => Deployed {
            kind: "external-link",
            source: None,
            tool: None,
            target: Some(target.as_str().to_owned()),
        },
        home::Content::Launcher { owner, .. } => Deployed {
            kind: "launcher",
            source: Some(String::new()),
            tool: Some(owner.to_string()),
            target: None,
        },
    }
}

/// A JSON string, or `null`.
fn nullable(text: Option<&str>) -> String {
    text.map_or_else(|| "null".to_owned(), render::quoted)
}

fn diff_op_word(op: DiffOp) -> &'static str {
    match op {
        DiffOp::Added => "added",
        DiffOp::Removed => "removed",
        DiffOp::Modified => "modified",
    }
}

fn change_text(change: &AtomChange) -> String {
    match change.kind {
        AtomKind::Script => String::from("script"),
        AtomKind::Interpreter => String::from("interpreter"),
        AtomKind::CommandDir => String::from("command dir"),
        AtomKind::HookEnv => format!("env {}", change.key),
        AtomKind::Destination => format!("destination {}", change.key),
        AtomKind::Variable => format!("variable {}", change.key),
        AtomKind::Tool => format!("tool {}", change.key.replace('\0', " ")),
        AtomKind::Hook => format!("hook {}", change.key),
        AtomKind::WorkspaceFile => format!("workspace {}", change.key),
    }
}

fn hook_reason_text(hook: &DueHook) -> String {
    match &hook.reason {
        HookDueReason::Repair => String::from("repair"),
        HookDueReason::Unrecorded => String::from("unrecorded"),
        HookDueReason::Changed(changes) => changes
            .iter()
            .map(change_text)
            .collect::<Vec<_>>()
            .join(", "),
    }
}

fn hook_reason_json(hook: &DueHook) -> String {
    let (reason, inputs) = match &hook.reason {
        HookDueReason::Repair => ("repair", Vec::new()),
        HookDueReason::Unrecorded => ("unrecorded", Vec::new()),
        HookDueReason::Changed(changes) => (
            "changed",
            changes
                .iter()
                .map(|change| {
                    let key = if change.kind == AtomKind::Tool {
                        change.key.replace('\0', ":")
                    } else {
                        change.key.clone()
                    };
                    format!(
                        "{{\"kind\":{},\"key\":{},\"op\":\"{}\"}}",
                        render::quoted(change.kind.word()),
                        render::quoted(&key),
                        diff_op_word(change.op),
                    )
                })
                .collect(),
        ),
    };
    format!(
        "{{\"name\":{},\"reason\":\"{reason}\",\"inputs\":[{}]}}",
        render::quoted(&hook.name),
        inputs.join(","),
    )
}

fn reason_json(reason: &Reason) -> String {
    match reason {
        Reason::Content { destination, .. } => format!(
            "{{\"kind\":\"content\",\"name\":{}}}",
            render::quoted(destination),
        ),
        Reason::Command { command, tool } => format!(
            "{{\"kind\":\"command\",\"name\":{},\"tool\":{}}}",
            render::quoted(command),
            render::quoted(tool),
        ),
        Reason::Tool(name) => format!("{{\"kind\":\"tool\",\"name\":{}}}", render::quoted(name)),
        Reason::Hook(name) => format!("{{\"kind\":\"hook\",\"name\":{}}}", render::quoted(name)),
        Reason::Env(name) => format!("{{\"kind\":\"env\",\"name\":{}}}", render::quoted(name)),
        Reason::Environment { from, to } => format!(
            "{{\"kind\":\"environment\",\"from\":{},\"to\":{}}}",
            render::quoted(from),
            render::quoted(to),
        ),
        Reason::Mirrors => String::from("{\"kind\":\"mirrors\"}"),
        Reason::Bin => String::from("{\"kind\":\"bin\"}"),
        Reason::Record => String::from("{\"kind\":\"record\"}"),
    }
}

/// The plan under `--json`, format 1 (docs/spec/cli.md, "`plan --json`").
fn plan_json(preview: &stage::Preview, plan: Option<&HomePlan>, rollback: Option<u64>) -> String {
    let sources: std::collections::BTreeMap<&str, &home::DestinationPlan> = plan
        .map(|plan| {
            plan.destinations
                .iter()
                .map(|at| (at.destination.as_str(), at))
                .collect()
        })
        .unwrap_or_default();
    let destinations: Vec<String> = preview
        .decided
        .iter()
        .map(|decided| {
            let (kind, source, tool, target) = if let Some(tc) = &decided.tool_copy {
                (
                    Some(tc.kind.word()),
                    Some(tc.source.clone()),
                    Some(tc.tool.clone()),
                    None,
                )
            } else {
                match sources
                    .get(decided.destination.as_str())
                    .copied()
                    .map(deployed)
                {
                    Some(found) => (Some(found.kind), found.source, found.tool, found.target),
                    None => (None, None, None, None),
                }
            };
            let target = target
                .map(|target| format!(",\"target\":{}", render::quoted(&target)))
                .unwrap_or_default();
            let content = if decided.content_changed {
                ",\"content\":\"changed\""
            } else {
                ""
            };
            format!(
                "{{\"destination\":{},\"action\":\"{}\",\"mode\":\"{}\",\"kind\":{},\"source\":{},\"tool\":{}{target},\"takes_over\":{},\"unprobed\":{}{content}}}",
                render::quoted(&decided.destination),
                action_word(&decided.action),
                decided.mode.word(),
                nullable(kind),
                nullable(source.as_deref()),
                nullable(tool.as_deref()),
                matches!(decided.action, Action::Displace),
                decided.unprobed,
            )
        })
        .collect();
    let list = |items: Vec<String>| items.join(",");
    let rollback_field = rollback
        .map(|n| format!(",\"rollback\":{n}"))
        .unwrap_or_default();
    format!(
        "{{\"format\":1,\"environment\":{},\"new_generation\":{},\"pending\":{},\"nothing\":{}{rollback_field},\"hooks\":[{}],\"hook_reasons\":[{}],\"unprobed\":[{}],\"reasons\":[{}],\"destinations\":[{}]}}",
        render::quoted(preview.env.as_deref().unwrap_or(resolve::DEFAULT)),
        !preview.same,
        preview.pending,
        preview.nothing(),
        list(
            preview
                .due
                .iter()
                .map(|hook| render::quoted(&hook.name))
                .collect()
        ),
        list(preview.due.iter().map(hook_reason_json).collect()),
        list(
            preview
                .unprobed
                .iter()
                .map(|dir| render::quoted(&dir.to_string_lossy()))
                .collect()
        ),
        list(preview.reasons.iter().map(reason_json).collect()),
        list(destinations),
    )
}

/// Maximum `content` reason lines printed without `--verbose` (RFC Part 1).
const CONTENT_REASON_CAP: usize = 20;

fn write_reasons(reasons: &[Reason], plan: Option<&HomePlan>, out: &mut Output<'_>) {
    let sources: std::collections::BTreeMap<&str, &str> = plan
        .map(|plan| {
            plan.destinations
                .iter()
                .filter_map(|at| match &at.content {
                    home::Content::File { path, .. } | home::Content::WholeTree { path, .. } => {
                        Some((at.destination.as_str(), path.as_str()))
                    }
                    home::Content::Tool { .. }
                    | home::Content::External { .. }
                    | home::Content::Launcher { .. } => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let verbose = out.is_verbose();
    let mut content_shown = 0usize;
    let mut content_omitted = 0usize;
    for reason in reasons {
        match reason {
            Reason::Content { destination, mode } => {
                if !verbose && content_shown >= CONTENT_REASON_CAP {
                    content_omitted = content_omitted.saturating_add(1);
                    continue;
                }
                content_shown = content_shown.saturating_add(1);
                let detail = match sources.get(destination.as_str()) {
                    Some(src) => format!("{}, from {src}", mode.word()),
                    None => mode.word().to_owned(),
                };
                out.say(&format!("  content {destination} ({detail})\n"));
            }
            Reason::Command { command, tool } => {
                out.say(&format!("  command {command} (tool {tool} changed)\n"));
            }
            Reason::Tool(name) => {
                out.say(&format!("  tool    {name}\n"));
            }
            Reason::Hook(name) => {
                out.say(&format!("  hook    {name}\n"));
            }
            Reason::Env(name) => {
                out.say(&format!("  env     {name}\n"));
            }
            Reason::Environment { from, to } => {
                out.say(&format!("  environment {from} → {to}\n"));
            }
            Reason::Mirrors => {
                out.say("  mirrors\n");
            }
            Reason::Bin => {
                out.say("  bin\n");
            }
            Reason::Record => {
                out.say("  record\n");
            }
        }
    }
    if content_omitted > 0 {
        out.say(&format!(
            "  and {content_omitted} more content changes (use --verbose for all)\n"
        ));
    }
}

/// What `plan` says: each destination that needs something, the reasons why a
/// new generation is proposed, the hooks that are due, or that nothing would
/// change.
fn planned_text(preview: &stage::Preview, plan: Option<&HomePlan>, out: &mut Output<'_>) {
    if preview.nothing() {
        out.say("Nothing to do\n");
        return;
    }
    let would = out.palette().bold("Would");
    let env = preview.env.as_deref().unwrap_or(resolve::DEFAULT);
    if !preview.same {
        out.say(&format!("{would} create a generation for `{env}`\n"));
        write_reasons(&preview.reasons, plan, out);
    }
    if preview.pending {
        out.say(&format!("{would} finish the apply that was interrupted\n"));
    }
    if preview.missing_objects {
        out.say("  restore missing objects of the current generation\n");
    }
    for decided in &preview.decided {
        if let Some(text) = line(decided) {
            out.say(&text);
        }
    }
    for hook in &preview.due {
        out.say(&format!(
            "  run hook {} ({})\n",
            hook.name,
            hook_reason_text(hook)
        ));
    }
}

/// What `plan --rollback [N]` says (RFC Part 2, `#794`).
fn rollback_planned_text(rb: &stage::RollbackPreview, out: &mut Output<'_>) {
    let preview = &rb.preview;
    let would = out.palette().bold("Would");
    if preview.pending {
        out.say(&format!("{would} finish the apply that was interrupted\n"));
        return;
    }
    let env = preview.env.as_deref().unwrap_or(resolve::DEFAULT);
    match rb.from {
        Some(from) => out.say(&format!(
            "{would} roll back `{env}` from generation {from} to generation {}\n",
            rb.target
        )),
        None => out.say(&format!(
            "{would} roll back `{env}` to generation {}\n",
            rb.target
        )),
    }
    write_reasons(&preview.reasons, None, out);
    for decided in &preview.decided {
        match &decided.action {
            Action::Nothing if !decided.unprobed => {}
            Action::Drift => {
                out.say(&format!(
                    "  drift   {} ({}; edited outside gripsack, would be left as it is)\n",
                    decided.destination,
                    decided.mode.word()
                ));
            }
            _ => {
                if let Some(text) = line(decided) {
                    out.say(&text);
                }
            }
        }
    }
    for hook in &preview.due {
        out.say(&format!(
            "  hook    {} (would run; a hook's earlier effects are not undone)\n",
            hook.name
        ));
    }
}
