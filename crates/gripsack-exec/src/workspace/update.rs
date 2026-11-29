//! Explicit external resolution updates. Captured repository bytes are selected
//! by the source bundle, not frozen to an earlier developer checkout in a lock.
mod retention;

use super::{
    acquire::{self, ResolutionMode},
    definitions::captured_definitions,
    pins::WorkspacePins,
    selection::Selection,
};
use crate::{
    Ctx, ExecError, LifecycleSession, UpdateMode,
    report::{SurveyReports, UpdateReport, UpdateStatus, UpdateSurvey},
};
use gripsack_ir::{
    Diagnostic, Ir, Severity, codes,
    workspace_model::{
        AcquisitionSource, WorkspaceCatalog, WorkspaceOutput, WorkspaceProducer,
        lock::{
            LockedPin, PlatformResolution, WORKSPACE_LOCK_VERSION, WorkspaceLock, platform_key,
        },
    },
};
use retention::Acquired;
pub(super) use retention::LockRoots;
use std::collections::BTreeSet;

pub(crate) fn update(ir: &Ir, ctx: &Ctx, mode: UpdateMode) -> Result<UpdateSurvey, ExecError> {
    if let Some(diagnostic) = gripsack_ir::sema::run(ir)
        .into_iter()
        .find(|diagnostic| diagnostic.severity == Severity::Error)
    {
        return Err(ExecError::Gate(diagnostic));
    }
    let workspace = &ir.workspace;
    let all;
    let selected = if ctx.only.is_empty() {
        all = workspace
            .outputs
            .iter()
            .map(|output| output.name().to_owned())
            .collect::<Vec<_>>();
        &all
    } else {
        &ctx.only
    };
    let session = LifecycleSession::acquire(&ctx.home)?;
    let mut pins = WorkspacePins::read(&ctx.repository)?;
    let old_conda: BTreeSet<_> = pins
        .lock
        .iter()
        .flat_map(|lock| lock.resolutions.values())
        .flat_map(|resolution| &resolution.pins)
        .filter(|pin| pin.conda.is_some())
        .map(|pin| pin.output.clone())
        .collect();
    let has_orphans = pins
        .lock
        .clone()
        .is_some_and(|mut lock| !prune_orphans(&mut lock, workspace).is_empty());
    if selected.is_empty() && old_conda.is_empty() && !has_orphans {
        // An interrupted removal can leave the lock's former closure protected
        // even when no declaration remains to visit on the next publication.
        if mode == UpdateMode::Publish
            && let Some(roots) = LockRoots::plan(
                ctx,
                &session,
                old_conda,
                pins.lock.as_ref(),
                Acquired::default(),
            )?
        {
            pins.publish(ctx, &session, None, Some(roots))?;
        }
        return SurveyReports::new(0).finish();
    }
    let selection = if selected.is_empty() {
        None
    } else {
        Some(Selection::admit(workspace, selected)?)
    };
    let definitions = captured_definitions(&ctx.repository)?;
    let changed_definitions = pins
        .lock
        .as_ref()
        .is_none_or(|lock| lock.definitions != definitions);
    let had_definitions = pins.lock.is_some();
    let previous_format = pins
        .lock
        .as_ref()
        .map(|lock| lock.lock_version)
        .filter(|version| *version != WORKSPACE_LOCK_VERSION);
    let mut lock = pins.take_for_update(definitions);
    let orphans = prune_orphans(&mut lock, workspace);
    let mut reports = SurveyReports::new(
        selection.as_ref().map_or(0, |s| s.required.len())
            + orphans.len()
            + usize::from(changed_definitions)
            + usize::from(previous_format.is_some()),
    );
    definition_rows(
        &mut reports,
        changed_definitions,
        had_definitions,
        previous_format,
    )?;
    orphan_rows(&mut reports, orphans)?;
    let mut acquired = Acquired::default();
    if let Some(selection) = selection {
        for name in selection.required {
            let declaration = selection.outputs[name];
            // When a selected name is no longer a provider package, no
            // partition of its former Conda pin can still apply.
            let retired = old_conda.contains(name)
                && !matches!(declaration, WorkspaceOutput::Package(package)
                    if matches!(package.producer, WorkspaceProducer::Provider { .. }))
                && remove_conda(&mut lock, name);
            let result = resolve_output(
                ctx,
                &session,
                workspace,
                declaration,
                mode,
                &mut lock,
                &mut acquired,
            );
            let status = match result {
                Ok(UpdateStatus::Skipped { .. } | UpdateStatus::Unchanged) if retired => {
                    UpdateStatus::Bumped {
                        old: Some("frozen Conda resolution".into()),
                        new: "no longer a Conda provider".into(),
                    }
                }
                Ok(status) => status,
                Err(error) if mode == UpdateMode::Check => UpdateStatus::Failed {
                    error: Box::new(error),
                },
                Err(error) => return Err(error),
            };
            reports.push(UpdateReport {
                output: name.into(),
                status,
                layout: Default::default(),
            })?;
        }
    }
    let survey = reports.finish()?;
    if mode == UpdateMode::Publish {
        let publish_lock = survey.summary().publishes_lock(mode);
        let roots = LockRoots::plan(ctx, &session, old_conda, Some(&lock), acquired)?;
        if publish_lock || roots.as_ref().is_some_and(LockRoots::needs_reconciliation) {
            pins.publish(ctx, &session, publish_lock.then_some(lock), roots)?;
        }
    }
    Ok(survey)
}

/// The rows every lock publication reports for its captured definitions and
/// format, whether or not any output is resolved.
fn definition_rows(
    reports: &mut SurveyReports,
    changed_definitions: bool,
    had_definitions: bool,
    previous_format: Option<u32>,
) -> Result<(), ExecError> {
    if changed_definitions {
        reports.push(UpdateReport {
            output: "workspace frontend/import pins".into(),
            status: UpdateStatus::Bumped {
                old: had_definitions.then(|| "previous captured definitions".into()),
                new: "current captured definitions".into(),
            },
            layout: Default::default(),
        })?;
    }
    if let Some(version) = previous_format {
        reports.push(UpdateReport {
            output: "workspace lock format".into(),
            status: UpdateStatus::Bumped {
                old: Some(format!("v{version}")),
                new: format!("v{WORKSPACE_LOCK_VERSION}"),
            },
            layout: Default::default(),
        })?;
    }
    Ok(())
}

/// Drop pins whose output this evaluation no longer declares as something
/// that can carry one (#430): a package or a service. Only this host's
/// os/arch resolutions are touched, whatever their ABI suffix: an output this
/// host does not declare may be declared on another machine sharing the lock.
/// Returns `(output, platform key)` for each dropped pin.
fn prune_orphans(lock: &mut WorkspaceLock, workspace: &WorkspaceCatalog) -> Vec<(String, String)> {
    let carriers: BTreeSet<&str> = workspace
        .outputs
        .iter()
        .filter(|output| {
            matches!(
                output,
                WorkspaceOutput::Package(_) | WorkspaceOutput::Service(_)
            )
        })
        .map(WorkspaceOutput::name)
        .collect();
    let host = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let mut dropped = Vec::new();
    let mut emptied = Vec::new();
    for (key, resolution) in &mut lock.resolutions {
        if key != &host && !key.starts_with(&format!("{host}-")) {
            continue;
        }
        let before = resolution.pins.len();
        resolution.pins.retain(|pin| {
            let keep = carriers.contains(pin.output.as_str());
            if !keep {
                dropped.push((pin.output.clone(), key.clone()));
            }
            keep
        });
        if before != 0 && resolution.pins.is_empty() && resolution.transitive.is_empty() {
            emptied.push(key.clone());
        }
    }
    for key in emptied {
        lock.resolutions.remove(&key);
    }
    dropped
}

fn orphan_rows(
    reports: &mut SurveyReports,
    orphans: Vec<(String, String)>,
) -> Result<(), ExecError> {
    for (output, platform) in orphans {
        reports.push(UpdateReport {
            output: format!("{output} ({platform})"),
            status: UpdateStatus::Bumped {
                old: Some("pinned".into()),
                new: "removed: output no longer declared".into(),
            },
            layout: Default::default(),
        })?;
    }
    Ok(())
}

/// `grip update --refresh` (#428): re-pin only what this grip and checkout
/// captured — the frontend/import definitions and the lock format — and
/// resolve nothing, so no package pin moves. This is the step after
/// installing a new grip, whose embedded SDK changes `definitions.frontend`.
pub(crate) fn refresh(ir: &Ir, ctx: &Ctx, mode: UpdateMode) -> Result<UpdateSurvey, ExecError> {
    if let Some(diagnostic) = gripsack_ir::sema::run(ir)
        .into_iter()
        .find(|diagnostic| diagnostic.severity == Severity::Error)
    {
        return Err(ExecError::Gate(diagnostic));
    }
    let session = LifecycleSession::acquire(&ctx.home)?;
    let mut pins = WorkspacePins::read(&ctx.repository)?;
    let Some(current) = pins.lock.as_ref() else {
        return Err(ExecError::Gate(Diagnostic::error(
            codes::EXEC_STEP,
            "there is no gripsack.lock to refresh; run `grip update` to create one",
        )));
    };
    let old_conda: BTreeSet<_> = current
        .resolutions
        .values()
        .flat_map(|resolution| &resolution.pins)
        .filter(|pin| pin.conda.is_some())
        .map(|pin| pin.output.clone())
        .collect();
    let definitions = captured_definitions(&ctx.repository)?;
    let changed_definitions = current.definitions != definitions;
    let previous_format =
        Some(current.lock_version).filter(|version| *version != WORKSPACE_LOCK_VERSION);
    let mut lock = pins.take_for_update(definitions);
    let orphans = prune_orphans(&mut lock, &ir.workspace);
    let mut reports = SurveyReports::new(
        usize::from(changed_definitions) + usize::from(previous_format.is_some()) + orphans.len(),
    );
    definition_rows(&mut reports, changed_definitions, true, previous_format)?;
    orphan_rows(&mut reports, orphans)?;
    let survey = reports.finish()?;
    if mode == UpdateMode::Publish {
        let publish_lock = survey.summary().publishes_lock(mode);
        let roots = LockRoots::plan(ctx, &session, old_conda, Some(&lock), Acquired::default())?;
        if publish_lock || roots.as_ref().is_some_and(LockRoots::needs_reconciliation) {
            pins.publish(ctx, &session, publish_lock.then_some(lock), roots)?;
        }
    }
    Ok(survey)
}

fn resolve_output(
    ctx: &Ctx,
    session: &LifecycleSession,
    workspace: &WorkspaceCatalog,
    declaration: &WorkspaceOutput,
    mode: UpdateMode,
    lock: &mut WorkspaceLock,
    acquired: &mut Acquired,
) -> Result<UpdateStatus, ExecError> {
    let name = declaration.name();
    let (key, next) = match declaration {
        WorkspaceOutput::Service(service) => (
            platform_key(&super::service_pins::platform()),
            super::service_pins::pin(service)?,
        ),
        WorkspaceOutput::Package(package) => {
            let WorkspaceProducer::Provider { provider } = &package.producer else {
                return Ok(UpdateStatus::Skipped {
                    reason: "no external source resolution",
                });
            };
            let key = platform_key(&package.target);
            let resolved = match provider {
                AcquisitionSource::CondaEnvironment(_) | AcquisitionSource::PixiLock(_) => {
                    let (next, inputs) = super::conda::resolve_update(
                        ctx,
                        session,
                        name,
                        provider,
                        &package.target,
                        workspace,
                        mode,
                    )?;
                    if mode == UpdateMode::Publish {
                        acquired.record(ctx, &next, inputs);
                    }
                    return Ok(upsert(lock, key, next));
                }
                AcquisitionSource::Fetch(fetch) => {
                    if acquire::repository_source(ctx, &fetch.fetch)?.is_some() {
                        let removed = lock.resolutions.get_mut(&key).is_some_and(|resolution| {
                            let before = resolution.pins.len();
                            resolution.pins.retain(|pin| pin.output != name);
                            before != resolution.pins.len()
                        });
                        return Ok(if removed {
                            UpdateStatus::Bumped {
                                old: Some("frozen repository snapshot".into()),
                                new: "current approved source bundle".into(),
                            }
                        } else {
                            UpdateStatus::Skipped {
                                reason: "repository source is captured by this evaluation",
                            }
                        });
                    }
                    if is_settled_release(provider, lock.resolutions.get(&key), name) {
                        return Ok(UpdateStatus::Unchanged);
                    }
                    let source = acquire::acquire(ctx, name, fetch, ResolutionMode::Update)?;
                    if mode == UpdateMode::Publish {
                        source.publish(ctx, session, name)?.resolved
                    } else {
                        source.resolved
                    }
                }
                AcquisitionSource::Package { manifest, .. } => {
                    if mode == UpdateMode::Publish {
                        super::sharing::acquire(ctx, session, manifest, ctx.fetch.limits())?
                    } else {
                        super::sharing::inspect_source(&ctx.home, manifest, ctx.fetch.limits())?
                            .map_err(|reason| {
                                let diagnostic = Diagnostic::error(codes::EXEC_STEP, reason);
                                ExecError::Gate(diagnostic.with_label(
                                    Some(declaration.span().clone()),
                                    "imported package declared here",
                                ))
                            })?
                    }
                    .resolved
                }
            };
            (
                key,
                LockedPin {
                    output: name.into(),
                    source: provider.locked(),
                    resolved,
                    conda: None,
                },
            )
        }
        _ => {
            return Ok(UpdateStatus::Skipped {
                reason: "no external source resolution",
            });
        }
    };
    Ok(upsert(lock, key, next))
}

/// A GitHub release that names its tag cannot resolve differently while the
/// declaration and its lock pin are unchanged, so update spends no API quota
/// on it. Unpinned (`latest`) releases are the thing update exists to bump.
fn is_settled_release(
    provider: &AcquisitionSource,
    resolution: Option<&PlatformResolution>,
    name: &str,
) -> bool {
    let AcquisitionSource::Fetch(fetch) = provider else {
        return false;
    };
    let gripsack_ir::FetchSpec::GithubRelease {
        version: Some(_), ..
    } = &fetch.fetch
    else {
        return false;
    };
    resolution
        .and_then(|resolution| resolution.pins.iter().find(|pin| pin.output == name))
        .is_some_and(|pin| {
            pin.conda.is_none() && pin.source == provider.locked() && pin.resolved.url.is_some()
        })
}

fn remove_conda(lock: &mut WorkspaceLock, name: &str) -> bool {
    let mut removed = false;
    for resolution in lock.resolutions.values_mut() {
        let before = resolution.pins.len();
        resolution
            .pins
            .retain(|pin| pin.output != name || pin.conda.is_none());
        removed |= resolution.pins.len() != before;
    }
    removed
}

fn upsert(lock: &mut WorkspaceLock, key: String, next: LockedPin) -> UpdateStatus {
    let pins = &mut lock
        .resolutions
        .entry(key)
        .or_insert_with(|| PlatformResolution {
            pins: Vec::new(),
            transitive: Vec::new(),
        })
        .pins;
    let previous = pins.iter_mut().find(|pin| pin.output == next.output);
    if previous.as_deref() == Some(&next) {
        return UpdateStatus::Unchanged;
    }
    let new = pin_label(&next);
    let old = if let Some(previous) = previous {
        let old = pin_label(previous);
        *previous = next;
        Some(old)
    } else {
        pins.push(next);
        None
    };
    UpdateStatus::Bumped { old, new }
}

fn pin_label(pin: &LockedPin) -> String {
    pin.resolved
        .version
        .clone()
        .or_else(|| pin.resolved.sha256.clone())
        .or_else(|| pin.resolved.tree256.clone())
        .expect("acquisition measures a source identity")
}

#[cfg(test)]
mod tests;
