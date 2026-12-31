//! Spec: docs/spec/deploy.md
//!
//! Whether `apply` would change anything, and what has drifted: one call of
//! `PreviewPlan::preview`, as `plan --check` makes it.

use crate::commands::deploy::{failure, home_of, home_plan_loaded, shared_lifecycle};
use crate::commands::not_settled;
use crate::output::Output;
use gripsack_engine::deploy::generation::Mode;
use gripsack_engine::deploy::stage;
use gripsack_engine::lock::driver::Loaded;
use gripsack_engine::port::{FsRead, Host, Locks};
use gripsack_engine::workspace;
use gripsack_manifest::diag::Report;
use std::path::{Path, PathBuf};

pub(super) struct StatusDrift {
    pub(super) destination: String,
    pub(super) mode: Mode,
    pub(super) link_replaced_by_file: bool,
    pub(super) source: Option<PathBuf>,
    pub(super) live_path: PathBuf,
}

impl StatusDrift {
    pub(super) fn remedies(&self) -> Vec<String> {
        let mut out = vec![String::from("leave it")];
        if self.link_replaced_by_file {
            out.push(format!(
                "set \"{}\" = \"copy\" in [files]",
                self.destination
            ));
        }
        if self.mode == Mode::Copy {
            if let Some(src) = &self.source {
                out.push(format!(
                    "grip adopt --copy {} (or cp {} {})",
                    self.destination,
                    self.live_path.display(),
                    src.display()
                ));
            } else {
                out.push(format!("grip adopt --copy {}", self.destination));
            }
        } else if self.mode != Mode::Absent {
            out.push(format!("grip adopt {}", self.destination));
        }
        out.push(format!("grip apply --take-over {}", self.destination));
        out
    }
}

pub(super) struct StatusForeign {
    pub(super) destination: String,
    pub(super) mode: Mode,
}

impl StatusForeign {
    pub(super) fn remedies(&self) -> Vec<String> {
        let mut out = vec![String::from("leave it")];
        if self.mode != Mode::Absent {
            out.push(format!("grip adopt {}", self.destination));
        }
        out.push(format!("grip apply --take-over {}", self.destination));
        out
    }
}

#[derive(Default)]
pub(super) struct HomeDetails {
    pub(super) drifted: Vec<StatusDrift>,
    pub(super) foreign: Vec<StatusForeign>,
    pub(super) best_effort: Vec<String>,
}

pub(super) enum HomeSummary {
    Unreadable,
    Settled {
        details: HomeDetails,
    },
    Changes {
        new_generation: bool,
        pending: bool,
        changed: usize,
        hooks: usize,
        details: HomeDetails,
    },
}

impl HomeSummary {
    pub(super) fn details(&self) -> Option<&HomeDetails> {
        match self {
            HomeSummary::Unreadable => None,
            HomeSummary::Settled { details } | HomeSummary::Changes { details, .. } => {
                Some(details)
            }
        }
    }
}

#[tauten::pure]
fn live_destination_path(dest: &str, home: &Path) -> PathBuf {
    match dest.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(dest),
    }
}

fn collect_details(
    preview: &stage::Preview,
    plan: &gripsack_manifest::home::HomePlan,
    workspace: &Path,
    home: &Path,
) -> HomeDetails {
    let sources: std::collections::BTreeMap<&str, PathBuf> = plan
        .destinations
        .iter()
        .filter_map(|at| match &at.content {
            gripsack_manifest::home::Content::File { path, .. } => {
                Some((at.destination.as_str(), workspace.join(path.as_str())))
            }
            gripsack_manifest::home::Content::Absent
            | gripsack_manifest::home::Content::Patch { .. }
            | gripsack_manifest::home::Content::WholeTree { .. }
            | gripsack_manifest::home::Content::Tool { .. }
            | gripsack_manifest::home::Content::External { .. }
            | gripsack_manifest::home::Content::Launcher { .. } => None,
        })
        .collect();
    let mut details = HomeDetails::default();
    for decided in &preview.decided {
        if decided.best_effort {
            details.best_effort.push(decided.destination.clone());
        }
        if matches!(decided.action, gripsack_kernel::deploy::Action::Drift) {
            if decided.managed {
                details.drifted.push(StatusDrift {
                    destination: decided.destination.clone(),
                    mode: decided.mode,
                    link_replaced_by_file: decided.link_replaced_by_file,
                    source: sources.get(decided.destination.as_str()).cloned(),
                    live_path: live_destination_path(&decided.destination, home),
                });
            } else {
                details.foreign.push(StatusForeign {
                    destination: decided.destination.clone(),
                    mode: decided.mode,
                });
            }
        }
    }
    details
}

/// Whether `apply` would change anything: one call of `PreviewPlan::preview`,
/// as `plan --check` makes it, reusing the already-loaded workspace files and
/// current generation environment (#864, #325).
pub(super) fn home_summary<F: FsRead, L: Locks>(
    fs: &F,
    host: &Host,
    found: &workspace::Workspace<F::Dir>,
    loaded: &Result<Loaded, Report>,
    current_env: Option<&str>,
    locked: bool,
    state: (&Path, &L),
) -> Result<HomeSummary, Report> {
    let (location, locks) = state;
    let home = home_of(host)?;
    let Ok(loaded) = loaded else {
        return Ok(HomeSummary::Unreadable);
    };
    if locked && not_settled(&loaded.manifest, &loaded.lock).is_some() {
        return Ok(HomeSummary::Unreadable);
    }
    // Its warnings are `plan`'s to say.
    let mut quiet = Vec::new();
    let mut sink = Vec::new();
    let mut out = Output::new(&mut quiet, &mut sink, crate::output::Terminal::default());
    let Ok((plan, _, _)) = home_plan_loaded(
        fs,
        host,
        found,
        &loaded.manifest,
        &loaded.lock,
        current_env,
        &mut out,
    ) else {
        return Ok(HomeSummary::Unreadable);
    };
    // `status` writes nothing.
    let _held = shared_lifecycle(fs, location, locks)?;
    let Ok(planned) = stage::preview_plan(fs, &plan, location, &home, &found.path) else {
        return Ok(HomeSummary::Unreadable);
    };
    let preview = planned
        .preview(fs, location, &home)
        .map_err(|error| failure(&error))?;
    let details = collect_details(&preview, &plan, &found.path, &home);
    if preview.nothing() {
        return Ok(HomeSummary::Settled { details });
    }
    let changed = preview
        .decided
        .iter()
        .filter(|decided| !matches!(decided.action, gripsack_kernel::deploy::Action::Nothing))
        .count();
    Ok(HomeSummary::Changes {
        new_generation: !preview.same,
        pending: preview.pending,
        changed,
        hooks: preview.due.len(),
        details,
    })
}

#[tauten::pure]
pub(super) fn home_line(summary: &HomeSummary) -> String {
    match summary {
        HomeSummary::Unreadable => {
            String::from("Home: the workspace cannot be planned; `grip plan` says why")
        }
        HomeSummary::Settled { .. } => String::from("Home: `grip apply` would change nothing"),
        HomeSummary::Changes {
            new_generation,
            pending,
            changed,
            hooks,
            ..
        } => {
            let mut parts = Vec::new();
            if *new_generation {
                parts.push(String::from("make a generation"));
            }
            if *pending {
                parts.push(String::from("finish the apply that was interrupted"));
            }
            if *changed > 0 {
                let s = if *changed == 1 { "" } else { "s" };
                parts.push(format!("change {changed} destination{s}"));
            }
            if *hooks > 0 {
                let s = if *hooks == 1 { "" } else { "s" };
                parts.push(format!("run {hooks} hook{s}"));
            }
            format!(
                "Home: `grip apply` would {}; `grip plan` lists it",
                parts.join(", ")
            )
        }
    }
}
