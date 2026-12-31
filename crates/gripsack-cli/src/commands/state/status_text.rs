//! Spec: docs/spec/deploy.md
//!
//! What `status` says as text, all of it a result.

use super::home::{HomeDetails, home_line};
use super::kept::kept;
use super::lock::{live_line, lock_line, trust_line};
use super::status::View;
use super::{env_name, when};
use crate::output::Output;
use gripsack_engine::deploy::Phase;

pub(super) fn status_text(view: &View, out: &mut Output<'_>) {
    generation_text(view, out);
    converging_text(view, out);
    for (path, detail) in &view.retained.other {
        out.line(&format!("{detail}: {}\n", path.display()));
    }
    out.line(&format!("{}\n", lock_line(&view.lock)));
    if let Some(trust) = trust_line(&view.pins) {
        out.line(&format!("{trust}\n"));
    }
    if let Some(live) = live_line(&view.pins) {
        out.line(&format!("{live}\n"));
    }
    if let Some(home) = &view.home {
        out.line(&format!("{}\n", home_line(home)));
        if let Some(details) = home.details() {
            details_text(details, out);
        }
    }
    kept_text(view, out);
}

/// The current generation.
fn generation_text(view: &View, out: &mut Output<'_>) {
    let overview = view.overview.as_ref();
    let Some((number, generation)) = overview.and_then(|overview| overview.current.as_ref()) else {
        out.line("No generation yet: `grip apply` makes the first\n");
        return;
    };
    let made = overview
        .and_then(|overview| overview.current_made)
        .and_then(when)
        .map(|time| format!(", made {time}"))
        .unwrap_or_default();
    out.line(&format!(
        "Generation {number} of `{}`{made}\n",
        env_name(generation.env.as_deref())
    ));
}

/// A convergence that is not finished.
fn converging_text(view: &View, out: &mut Output<'_>) {
    let Some(Phase::Converging { from, to }) =
        view.overview.as_ref().map(|overview| overview.phase)
    else {
        return;
    };
    let left = match from {
        0 => String::from("no generation"),
        number => format!("generation {number}"),
    };
    let next = if view.retained.other.is_empty() {
        "the next `grip apply`, `grip rollback` or `grip gc` finishes it"
    } else {
        "inspect the paths below before retrying"
    };
    out.line(&format!(
        "Converging from {left} to generation {to}: {next}\n"
    ));
}

/// The destinations that need a look.
fn details_text(details: &HomeDetails, out: &mut Output<'_>) {
    if !details.drifted.is_empty() {
        out.line("Drifted:\n");
        for item in &details.drifted {
            let kind = if item.link_replaced_by_file {
                "link replaced by a file"
            } else {
                item.mode.word()
            };
            out.line(&format!(
                "  {} ({kind}; {})\n",
                item.destination,
                item.remedies().join("; ")
            ));
        }
    }
    if !details.foreign.is_empty() {
        out.line("Foreign:\n");
        for item in &details.foreign {
            out.line(&format!(
                "  {} ({}; {})\n",
                item.destination,
                item.mode.word(),
                item.remedies().join("; ")
            ));
        }
    }
    if !details.best_effort.is_empty() {
        out.line("Best effort:\n");
        for dest in &details.best_effort {
            out.line(&format!("  {dest} (filesystem keeps no permission bits)\n"));
        }
    }
}

/// Every record of `roots/displaced/`.
fn kept_text(view: &View, out: &mut Output<'_>) {
    let Some(overview) = &view.overview else {
        return;
    };
    let records = view.records();
    if records.is_empty() {
        return;
    }
    let count = records.len();
    let any_captured = records.iter().any(|record| {
        let archive = record.copy(&overview.path);
        view.retained
            .captured
            .iter()
            .any(|item| item.archive == archive)
    });
    let noun = match (any_captured, count) {
        (true, 1) => "item",
        (true, _) => "items",
        (false, 1) => "file",
        (false, _) => "files",
    };
    out.line(&format!("Kept by gripsack: {count} {noun} of yours\n"));
    let verbose = out.is_verbose();
    for record in records {
        out.line(&format!(
            "  {}\n",
            kept(record, &overview.path, &view.retained.captured, verbose)
        ));
    }
}
