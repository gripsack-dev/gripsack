//! Spec: docs/spec/deploy.md
//!
//! What `status` and `status PATH` say of a record of `roots/displaced/`: the
//! path to copy the file from (`DEP-22`).

use crate::render;
use gripsack_engine::deploy::interpret::{Kind, Record};
use gripsack_engine::deploy::retained::Captured;
use std::path::Path;

/// Where the user copies a record's file from, and why it is kept.
pub(super) fn copy_from(record: &Record, state: &Path) -> String {
    let why = match record.kind {
        Kind::Displaced => "it came out unexpectedly",
        Kind::Unrestored => "it could not be put back",
        Kind::TakenOver => "`--take-over` replaced it",
    };
    format!(
        "copy it from {} ({why}, generation {})",
        record.copy(state).display(),
        record.generation
    )
}

/// A record as `status` lists it: a completed `--take-over` directory is one
/// concise `destination → visible copy (taken over, generation N)` line, with
/// its private archive and caveat under `--verbose` (#660); other records keep
/// their archive path and reason.
#[tauten::pure]
pub(super) fn kept(record: &Record, state: &Path, captured: &[Captured], verbose: bool) -> String {
    let archive = record.copy(state);
    if let Some(taken) = captured.iter().find(|item| item.archive == archive) {
        if verbose {
            format!(
                "{} → {} (taken over, generation {}; private archive {}; the archived and captured occupants may differ; inspect by hand)",
                record.destination,
                taken.aside.display(),
                record.generation,
                taken.archive.display()
            )
        } else {
            format!(
                "{} → {} (taken over, generation {})",
                record.destination,
                taken.aside.display(),
                record.generation
            )
        }
    } else {
        format!("{}: {}", record.destination, copy_from(record, state))
    }
}

fn record_kind_word(kind: Kind) -> &'static str {
    match kind {
        Kind::Displaced => "displaced",
        Kind::Unrestored => "unrestored",
        Kind::TakenOver => "taken-over",
    }
}

#[tauten::pure]
pub(super) fn kept_record_json(
    record: &Record,
    state: &Path,
    captured: &[Captured],
    include_dest: bool,
) -> String {
    let archive = record.copy(state);
    let aside = captured
        .iter()
        .find(|item| item.archive == archive)
        .map(|item| render::quoted(&item.aside.to_string_lossy()))
        .unwrap_or_else(|| "null".to_owned());
    let dest = if include_dest {
        format!("\"destination\":{},", render::quoted(&record.destination))
    } else {
        String::new()
    };
    format!(
        "{{{dest}\"generation\":{},\"kind\":\"{}\",\"archive\":{},\"aside\":{aside}}}",
        record.generation,
        record_kind_word(record.kind),
        render::quoted(&archive.to_string_lossy()),
    )
}
