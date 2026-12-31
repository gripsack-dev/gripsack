//! Spec: docs/spec/authoring.md
//!
//! `grip add`, `grip remove` and `grip adopt`: validate command-line arguments, check
//! `--locked`, hand the edit and lock completion to [`gripsack_engine::author`],
//! and format the `Added` / `Removed` lines.

use super::lock::{machine_mirrors, no_state, short, verb};
use super::{Caps, Told, selected};
use crate::exit::Outcome;
use crate::output::Output;
use crate::render::Palette;
use gripsack_engine::author;
use gripsack_engine::author::adopt::{self, AdoptMode, AdoptRequest};
use gripsack_engine::env;
use gripsack_engine::fetch::limits::FetchLimits;
use gripsack_engine::lock::driver::{DownloadPolicy, Line, LockCaps};
use gripsack_engine::port::{Fs, Locks, Net, Spawn, Spool};
use gripsack_engine::progress::Progress;
use gripsack_engine::state;
use gripsack_engine::workspace::{self, Scope};
use gripsack_manifest::diag::{Code, CommandCode, Diagnostic, LockCode, Report};
use gripsack_manifest::edit::{self, ParsedSpec};
use std::path::Path;
use std::time::Duration;

const REQUEST_TIME: Duration = Duration::from_secs(600);

/// `grip add SPEC… [-e ENV] [--name NAME]`.
///
/// # Errors
///
/// `E0220` under `--locked`, `E0402` for an invalid `-e ENV`, `E0702` for an
/// invalid `SPEC` or `--name` with multiple specs, or whatever
/// [`gripsack_engine::author::add`] refuses.
pub(super) fn add<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    told: &Told,
    env_arg: Option<&str>,
    explicit_name: Option<&str>,
    raw_specs: &[String],
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    if told.locked {
        return Err(Report::one(
            Diagnostic::new(
                Code::Lock(LockCode::LockNotSettled),
                "`grip add` cannot edit `gripsack.toml` and `gripsack.lock` under `--locked`",
            )
            .help("drop `--locked` to add the tool and complete the lock"),
        ));
    }
    if explicit_name.is_some() && raw_specs.len() > 1 {
        return Err(Report::one(
            Diagnostic::new(
                Code::Command(CommandCode::InvalidToolSpec),
                "`--name` can only be used with a single tool specification",
            )
            .help("add one tool at a time when naming it with `--name NAME`"),
        ));
    }
    let env_name = selected(env_arg).map_err(Report::one)?;

    let mut parsed: Vec<ParsedSpec> = Vec::with_capacity(raw_specs.len());
    let mut spec_errors: Vec<Diagnostic> = Vec::new();
    for raw in raw_specs {
        match edit::parse_spec(raw, explicit_name) {
            Ok(spec) => parsed.push(spec),
            Err(diag) => spec_errors.push(diag),
        }
    }
    if let Some(report) = Report::in_order(spec_errors) {
        return Err(report);
    }

    let start = told.start.as_path();
    let found = workspace::discover(caps.fs, caps.host, start, told.scope)?;
    let (Some(location), Some(state_locks)) = (state::location(caps.host), &caps.state) else {
        return Err(no_state(
            &"neither `GRIPSACK_HOME` nor `HOME` is an absolute path",
        ));
    };
    let opened_state = env::open_state(caps.fs, &location).map_err(|error| {
        if let env::EnvError::State(st) = &error {
            if let Some(report) = super::marker_report(st) {
                return report;
            }
            if st.chmod().is_some() {
                return super::opened(&error);
            }
        }
        no_state(&error)
    })?;
    let mirrors = machine_mirrors(caps.fs, caps.host)?;

    let lock_caps = LockCaps {
        progress: Progress::default(),
        fs: caps.fs,
        net: caps.net,
        spawn: caps.spawn,
        helper: caps.helper,
        spool: caps.spool,
        locks: state_locks.locks,
        host: caps.host,
        network: caps.network,
        state: &opened_state,
        environment: env_name.as_ref(),
        downloads: DownloadPolicy {
            mirrors: &mirrors,
            limits: FetchLimits::default(),
            time: REQUEST_TIME,
        },
    };
    let outcome = author::add(
        &found,
        start,
        env_name.as_ref(),
        &parsed,
        &lock_caps,
        out.sources(),
    )?;

    let palette = out.palette();
    for (idx, resolved) in outcome.resolved.iter().enumerate() {
        let is_repin = outcome.repinned.contains(&resolved.name);
        let note_new_env = outcome.created_env && idx == 0;
        out.say(&format_added_line(
            resolved,
            palette,
            is_repin,
            note_new_env,
        ));
    }
    out.diagnostics(&outcome.warnings);
    if found.kind == workspace::Kind::Home {
        out.say("run `grip apply` to deploy\n");
    }
    Ok(Outcome::Done)
}

/// `grip remove NAME…`.
///
/// # Errors
///
/// `E0220` under `--locked`, or whatever [`gripsack_engine::author::remove`] refuses.
pub(super) fn remove<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    told: &Told,
    names: &[String],
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    if told.locked {
        return Err(Report::one(
            Diagnostic::new(
                Code::Lock(LockCode::LockNotSettled),
                "`grip remove` cannot edit `gripsack.toml` and `gripsack.lock` under `--locked`",
            )
            .help("drop `--locked` to remove the tool and update the lock"),
        ));
    }
    let start = told.start.as_path();
    let found = workspace::discover(caps.fs, caps.host, start, told.scope)?;
    let (Some(location), Some(state_locks)) = (state::location(caps.host), &caps.state) else {
        return Err(no_state(
            &"neither `GRIPSACK_HOME` nor `HOME` is an absolute path",
        ));
    };
    let opened_state = env::open_state(caps.fs, &location).map_err(|error| {
        if let env::EnvError::State(st) = &error {
            if let Some(report) = super::marker_report(st) {
                return report;
            }
            if st.chmod().is_some() {
                return super::opened(&error);
            }
        }
        no_state(&error)
    })?;
    let mirrors = machine_mirrors(caps.fs, caps.host)?;

    let lock_caps = LockCaps {
        progress: Progress::default(),
        fs: caps.fs,
        net: caps.net,
        spawn: caps.spawn,
        helper: caps.helper,
        spool: caps.spool,
        locks: state_locks.locks,
        host: caps.host,
        network: caps.network,
        state: &opened_state,
        environment: None,
        downloads: DownloadPolicy {
            mirrors: &mirrors,
            limits: FetchLimits::default(),
            time: REQUEST_TIME,
        },
    };
    let outcome = author::remove(&found, start, names, &lock_caps, out.sources())?;

    let palette = out.palette();
    for name in &outcome.removed {
        out.say(&format!(
            "{} {}\n",
            verb(palette, "Removed"),
            palette.bold(name.as_str())
        ));
    }
    if found.kind == workspace::Kind::Home {
        out.say("run `grip apply` to deploy\n");
    }
    Ok(Outcome::Done)
}

/// The mode the flags of `grip adopt` ask for; clap lets one of them be given.
///
/// # Errors
///
/// `E0707` for a text of `--patch` that is not a key.
pub(super) fn adopt_mode(
    (copy, seed, block): (bool, bool, bool),
    patch: &[String],
) -> Result<Option<AdoptMode>, Report> {
    if !patch.is_empty() {
        let keys: Result<Vec<_>, _> = patch.iter().map(|raw| edit::parse_key(raw)).collect();
        return Ok(Some(AdoptMode::Patch(keys.map_err(Report::one)?)));
    }
    Ok(if copy {
        Some(AdoptMode::Copy)
    } else if seed {
        Some(AdoptMode::Seed)
    } else if block {
        Some(AdoptMode::Block)
    } else {
        None
    })
}

/// `grip adopt PATH [--copy | --seed | --block | --patch KEYS] [-e ENV]`.
///
/// Always targets the home workspace; never modifies `$HOME` or `$GRIPSACK_HOME`.
///
/// # Errors
///
/// `E0402` for an invalid `-e ENV`, `E0404` when no home workspace exists,
/// `E0707`/`E0708` on refusal, or whatever [`adopt::adopt`] returns.
pub(super) fn adopt_cmd<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    told: &Told,
    env_arg: Option<&str>,
    mode: Option<AdoptMode>,
    raw_path: &Path,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let env_name = selected(env_arg).map_err(Report::one)?;
    let start = told.start.as_path();
    let found = workspace::discover(caps.fs, caps.host, start, Scope::Home)?;
    let state_location =
        state::location(caps.host).filter(|path| workspace::physical_path(caps.fs, path).is_some());
    let locks = state_location
        .as_ref()
        .and_then(|_| caps.state.as_ref().map(|s| s.locks));
    let req = AdoptRequest {
        start,
        raw_path,
        env: env_name.as_ref(),
        mode,
    };
    let outcome = adopt::adopt(
        caps.fs,
        &found,
        caps.host,
        state_location.as_deref(),
        locks,
        &req,
        out.sources(),
    )?;

    let palette = out.palette();
    let total_written = outcome.copied.saturating_add(outcome.overwritten);
    if total_written == 0 {
        if outcome.unchanged > 0 {
            out.say(&format!(
                "{} {} already met\n",
                verb(palette, "Unchanged"),
                counted(outcome.unchanged, "destination")
            ));
        }
        if outcome.left_out > 0 {
            out.say(&format!(
                "{} {}\n",
                verb(palette, "Left out"),
                counted(outcome.left_out, "excluded file")
            ));
        }
        return Ok(Outcome::Done);
    }

    out.say(&format!(
        "{} {} into {}\n",
        verb(palette, "Adopted"),
        counted(total_written, "file"),
        outcome.target_prefix
    ));
    let mut parts: Vec<String> = Vec::new();
    if outcome.will_link > 0 {
        parts.push(format!(
            "{} will be linked",
            counted(outcome.will_link, "destination")
        ));
    }
    if outcome.will_copy > 0 {
        parts.push(format!(
            "{} will be copied",
            counted(outcome.will_copy, "destination")
        ));
    }
    if outcome.will_stay > 0 {
        parts.push(if outcome.will_stay == 1 {
            "1 destination will stay as it is".to_owned()
        } else {
            format!("{} destinations will stay as they are", outcome.will_stay)
        });
    }
    if !parts.is_empty() {
        out.say(&format!(
            "             {}, none taken over\n",
            parts.join(", ")
        ));
    }
    if outcome.left_out > 0 {
        out.say(&format!(
            "{} {}\n",
            verb(palette, "Left out"),
            counted(outcome.left_out, "excluded file")
        ));
    }
    out.say("   = run `grip apply`\n");
    Ok(Outcome::Done)
}

/// `1 file`, `2 files`.
fn counted(number: usize, what: &str) -> String {
    let plural = if number == 1 { "" } else { "s" };
    format!("{number} {what}{plural}")
}

fn format_added_line(
    resolved: &Line,
    palette: Palette,
    is_repin: bool,
    note_new_env: bool,
) -> String {
    let name = palette.bold(resolved.name.as_str());
    let version = short(&resolved.version);
    let commands: Vec<&str> = resolved.commands.iter().map(|c| c.as_str()).collect();
    if is_repin
        && let Some(old) = &resolved.moved_from
        && old != &resolved.version
    {
        return format!(
            "{} {name} {} → {version}\n",
            verb(palette, "Updated"),
            short(old)
        );
    }
    let word = if is_repin { "Updated" } else { "Added" };
    let mut text = format!("{} {name}", verb(palette, word));
    if !version.is_empty() {
        text.push(' ');
        text.push_str(version);
    }
    if !resolved.detail.is_empty() {
        text.push_str(&format!(" ({})", resolved.detail));
    }
    if !commands.is_empty() {
        text.push_str(&format!("   {}", commands.join(", ")));
    }
    if note_new_env {
        text.push_str(" (new environment)");
    }
    text.push('\n');
    text
}
