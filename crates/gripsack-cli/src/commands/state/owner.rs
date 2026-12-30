//! Spec: docs/spec/deploy.md
//!
//! `grip status PATH`: whether the path is a destination of the current
//! generation, its mode, the layer of the workspace that supplies it, what it
//! displaced, and the records kept from it.

use super::kept::{copy_from, kept_record_json};
use crate::commands::deploy::home_of;
use crate::commands::{Told, load, selected};
use crate::exit::Outcome;
use crate::output::Output;
use crate::render;
use gripsack_engine::deploy::generation::Generation;
use gripsack_engine::deploy::interpret::Record;
use gripsack_engine::deploy::overview::Overview;
use gripsack_engine::deploy::retained::Captured;
use gripsack_engine::deploy::stage;
use gripsack_engine::port::{FsRead, Host};
use gripsack_engine::workspace::{self, Scope};
use gripsack_manifest::diag::{Report, Sources};
use gripsack_manifest::resolve;
use std::path::{Component, Path, PathBuf};

/// `PATH` as a destination is written: `~/P` below `$HOME`, `/P` otherwise,
/// from where `grip` started. No link is followed: a destination is the
/// path the manifest names.
fn destination(path: &Path, start: &Path, home: &Path) -> String {
    let text = path.to_string_lossy();
    let absolute = match text.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if text == "~" => home.to_path_buf(),
        None => start.join(path),
    };
    let mut clean = PathBuf::from("/");
    for component in absolute.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::ParentDir => {
                clean.pop();
            }
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    match clean.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => String::from("~"),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => clean.display().to_string(),
    }
}

/// `grip status PATH`: who owns a path.
pub(super) fn owner<F: FsRead>(
    fs: &F,
    host: &Host,
    told: &Told,
    overview: &Overview,
    captured: &[Captured],
    asked: &Path,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let home = home_of(host)?;
    let destination = destination(asked, &told.start, &home);
    let verbose = out.is_verbose();
    let records: Vec<&Record> = overview
        .records
        .iter()
        .filter(|record| record.destination == destination)
        .collect();
    if out.json() {
        let kept_rows: Vec<String> = records
            .iter()
            .map(|r| kept_record_json(r, &overview.path, captured, false))
            .collect();
        let (managed, gen_num, mode, layer_name, displaced) = match &overview.current {
            Some((number, generation)) => match generation.slot(&destination) {
                Some(slot) => {
                    let layer_name = layer(fs, host, told, generation, &destination);
                    let displaced = slot.displaced.map(|d| {
                        let leaf = destination.rsplit('/').next().unwrap_or(&destination);
                        overview
                            .path
                            .join("private")
                            .join(d.object.to_string())
                            .join(leaf)
                            .to_string_lossy()
                            .into_owned()
                    });
                    (
                        true,
                        number.to_string(),
                        render::quoted(slot.mode.word()),
                        layer_name.map_or_else(|| "null".to_owned(), |l| render::quoted(&l)),
                        displaced.map_or_else(|| "null".to_owned(), |d| render::quoted(&d)),
                    )
                }
                None => (
                    false,
                    number.to_string(),
                    "null".to_owned(),
                    "null".to_owned(),
                    "null".to_owned(),
                ),
            },
            None => (
                false,
                "null".to_owned(),
                "null".to_owned(),
                "null".to_owned(),
                "null".to_owned(),
            ),
        };
        out.member(
            "status",
            format!(
                "{{\"format\":1,\"destination\":{},\"managed\":{managed},\"generation\":{gen_num},\"mode\":{mode},\"layer\":{layer_name},\"displaced\":{displaced},\"kept\":[{}]}}",
                render::quoted(&destination),
                kept_rows.join(","),
            ),
        );
        return Ok(Outcome::Done);
    }
    let format_record = |record: &Record| {
        let archive = record.copy(&overview.path);
        if let Some(taken) = captured.iter().find(|item| item.archive == archive) {
            if verbose {
                format!(
                    "{} (taken over, generation {}; private archive {}; the archived and captured occupants may differ; inspect by hand)",
                    taken.aside.display(),
                    record.generation,
                    taken.archive.display()
                )
            } else {
                format!(
                    "{} (taken over, generation {})",
                    taken.aside.display(),
                    record.generation
                )
            }
        } else {
            copy_from(record, &overview.path)
        }
    };
    let Some((number, generation)) = &overview.current else {
        out.line(&format!(
            "{destination} is not managed: there is no generation\n"
        ));
        for record in records {
            out.line(&format!(
                "  gripsack kept what stood there: {}\n",
                format_record(record)
            ));
        }
        return Ok(Outcome::Done);
    };
    let Some(slot) = generation.slot(&destination) else {
        out.line(&format!(
            "{destination} is not a destination of generation {number}\n"
        ));
        for record in records {
            out.line(&format!(
                "  gripsack kept what stood there: {}\n",
                format_record(record)
            ));
        }
        return Ok(Outcome::Done);
    };
    out.line(&format!(
        "{destination} is a destination of generation {number}: {}\n",
        slot.mode.word()
    ));
    if let Some(layer) = layer(fs, host, told, generation, &destination) {
        out.line(&format!("  supplied by the layer `{layer}`\n"));
    }
    if let Some(displaced) = slot.displaced {
        let leaf = destination.rsplit('/').next().unwrap_or(&destination);
        out.line(&format!(
            "  it displaced what stood there, kept at {}\n",
            overview
                .path
                .join("private")
                .join(displaced.object.to_string())
                .join(leaf)
                .display()
        ));
    }
    for record in records {
        out.line(&format!(
            "  gripsack kept what stood there: {}\n",
            format_record(record)
        ));
    }
    Ok(Outcome::Done)
}

/// The layer of the home workspace that supplies `destination` in the
/// environment of `generation`, as the workspace is now; `None` when it
/// cannot be planned or no longer has the destination.
fn layer<F: FsRead>(
    fs: &F,
    host: &Host,
    told: &Told,
    generation: &Generation,
    destination: &str,
) -> Option<String> {
    let found = workspace::discover(fs, host, &told.start, Scope::Home).ok()?;
    let mut sources = Sources::new();
    let mut diagnostics = Vec::new();
    let (Some(manifest), Some(lock)) =
        load(fs, &found, &told.start, &mut sources, &mut diagnostics)
    else {
        return None;
    };
    let environment = selected(generation.env.as_deref()).ok()?;
    let listing = stage::listing(fs, &found.path, &manifest).ok()?;
    let plan = gripsack_manifest::home::home_plan(&manifest, &lock, environment.as_ref(), &listing)
        .ok()?;
    plan.destinations
        .iter()
        .find(|planned| planned.destination.as_str() == destination)
        .map(|planned| {
            planned
                .layer
                .as_ref()
                .map_or(resolve::DEFAULT, |name| name.as_str())
                .to_owned()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_spelled_as_a_destination() {
        let home = Path::new("/home/u");
        let start = Path::new("/home/u/dots");
        for (asked, want) in [
            ("~/.bashrc", "~/.bashrc"),
            ("../.config/app.toml", "~/.config/app.toml"),
            ("/home/u/.profile", "~/.profile"),
            ("/etc/hosts", "/etc/hosts"),
            ("./x/../y", "~/dots/y"),
        ] {
            assert_eq!(destination(Path::new(asked), start, home), want, "{asked}");
        }
    }
}
