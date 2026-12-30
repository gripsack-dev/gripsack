//! Spec: docs/spec/deploy.md
//!
//! `grip generations`: each generation with its number, when it was made, its
//! environment, whether `current` names it or a convergence is leaving it, and
//! whether a rollback can reach it.

use super::{env_name, location, when};
use crate::commands::deploy::failure;
use crate::exit::Outcome;
use crate::output::Output;
use crate::render;
use gripsack_engine::deploy::overview::{self, Listed, Reach};
use gripsack_engine::port::{FsRead, Host, Locks};
use gripsack_manifest::diag::Report;

/// When a generation was made, as `generations` shows it.
fn made(listed: &Listed) -> String {
    listed
        .made
        .and_then(when)
        .unwrap_or_else(|| String::from("time unknown"))
}

/// A digest as a line shows it: its first twelve digits.
fn short(text: &str) -> &str {
    text.get(..12).unwrap_or(text)
}

/// `grip generations`.
///
/// # Errors
///
/// `E0502` for state another release wrote; `E0509` when it cannot be read.
pub(in crate::commands) fn generations<F: FsRead, L: Locks>(
    fs: &F,
    host: &Host,
    locks: Option<&L>,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let (location, locks) = location(host, locks)?;
    let overview = overview::read(fs, &location, locks).map_err(|error| failure(&error))?;
    let listed = overview
        .as_ref()
        .map(|overview| overview.generations.as_slice())
        .unwrap_or_default();
    if out.json() {
        let rows: Vec<String> = listed
            .iter()
            .rev()
            .map(|item| {
                let made = item.made.map_or_else(|| "null".to_owned(), |t| t.to_string());
                let (reachable, missing_object, unreadable) = match &item.reach {
                    Reach::Whole => (true, "null".to_owned(), "null".to_owned()),
                    Reach::Missing(object) => {
                        (false, render::quoted(&object.to_string()), "null".to_owned())
                    }
                    Reach::Unreadable(why) => (false, "null".to_owned(), render::quoted(why)),
                };
                format!(
                    "{{\"number\":{},\"environment\":{},\"made\":{made},\"current\":{},\"left\":{},\"reachable\":{reachable},\"missing_object\":{missing_object},\"unreadable\":{unreadable}}}",
                    item.number,
                    render::quoted(env_name(item.env.as_deref())),
                    item.current,
                    item.left,
                )
            })
            .collect();
        out.member(
            "generations",
            format!("{{\"format\":1,\"generations\":[{}]}}", rows.join(",")),
        );
        return Ok(Outcome::Done);
    }
    if listed.is_empty() {
        out.line("No generation yet: `grip apply` makes the first\n");
        return Ok(Outcome::Done);
    }
    let width = listed
        .iter()
        .map(|listed| env_name(listed.env.as_deref()).len())
        .max()
        .unwrap_or(0);
    for listed in listed.iter().rev() {
        let mut marks = Vec::new();
        if listed.current {
            marks.push(String::from("current"));
        }
        if listed.left {
            marks.push(String::from("being left"));
        }
        match &listed.reach {
            Reach::Whole => {}
            Reach::Missing(object) => marks.push(format!(
                "cannot be rolled back to: the store lacks {}",
                short(&object.to_string())
            )),
            Reach::Unreadable(_) => marks.push(String::from("its manifest cannot be read")),
        }
        let env = env_name(listed.env.as_deref());
        let marks = if marks.is_empty() {
            String::new()
        } else {
            format!("  ({})", marks.join("; "))
        };
        let line = format!(
            "{:>4}  {}  {env:<width$}{marks}",
            listed.number,
            made(listed)
        );
        out.line(&format!("{}\n", line.trim_end()));
    }
    Ok(Outcome::Done)
}
