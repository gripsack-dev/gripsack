//! Spec: docs/spec/authoring.md
//!
//! `release_paths`: the workspace without some destinations. An entry that
//! names a destination goes with its lines; a file of `home/` that is
//! deployed because it is there goes itself, which is for the caller to do.

use super::document::Document;
use super::splice::apply_edits;
use super::tables::files_table_path;
use crate::diag::{Code, CommandCode, Diagnostic, FileCode, FileId, Report, Span};
use crate::home::{Content, DestinationPlan, HomePlan, WorkspaceListing, home_plan};
use crate::layers;
use crate::lock::Lock;
use crate::model::Manifest;
use crate::names::{Destination, EnvName, RelPath};
use crate::syntax;

/// A destination the workspace no longer gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Released {
    /// The destination.
    pub destination: Destination,
    /// The file of the workspace that is deployed because it is there, and
    /// has to go.
    pub file: Option<RelPath>,
}

/// The result of [`release_paths`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseEdit {
    /// Edited `gripsack.toml` text, verified by [`crate::read`].
    pub text: String,
    /// Whether the bytes of `gripsack.toml` changed.
    pub changed: bool,
    /// What was taken away, in order; a destination that several layers give
    /// is there once for each.
    pub released: Vec<Released>,
}

/// More layers than any destination has.
const ROUNDS: usize = 256;

/// The workspace without the destinations `covers` names, in the environment
/// `env`: each layer that gives one is taken away, until none does.
///
/// # Errors
///
/// `E0709` for a command, and for one file of a tree an entry names; `E0706`
/// for an entry in a form `grip` does not edit; what the readers and
/// [`home_plan`] refuse, of the file as it is and as it becomes.
pub fn release_paths(
    file: FileId,
    text: &str,
    lock: &Lock,
    env: Option<&EnvName>,
    listing: &WorkspaceListing,
    covers: &dyn Fn(&Destination) -> bool,
) -> Result<ReleaseEdit, Report> {
    let mut edited = text.to_owned();
    let mut listing = listing.clone();
    let mut released: Vec<Released> = Vec::new();
    for _ in 0..ROUNDS {
        let manifest = crate::read(file, &edited)?;
        let plan = home_plan(&manifest, lock, env, &listing)?;
        let Some(next) = first(&plan, covers) else {
            return Ok(ReleaseEdit {
                changed: edited != text,
                text: edited,
                released,
            });
        };
        let destination = &next.destination;
        if next.command {
            return Err(refused(
                format!("`{destination}` is a command of a tool and cannot be released"),
                "copy the program to another place, or remove the tool with `grip remove`",
                None,
            ));
        }
        let file_of_home = match (&next.content, next.span) {
            (Content::File { path, .. }, None) => Some(path.clone()),
            (_, Some(span)) => {
                edited = without(file, &edited, &manifest, env, (destination, span), covers)?;
                None
            }
            (_, None) => {
                return Err(refused(
                    format!("`{destination}` comes from no entry and no file"),
                    "remove what gives it from the workspace, then release it",
                    None,
                ));
            }
        };
        if let Some(path) = &file_of_home {
            listing.without(path);
        }
        released.push(Released {
            destination: destination.clone(),
            file: file_of_home,
        });
    }
    Err(refused(
        "the workspace gives the path again and again".to_owned(),
        "remove what gives it from the workspace, then release it",
        None,
    ))
}

fn first<'p>(
    plan: &'p HomePlan,
    covers: &dyn Fn(&Destination) -> bool,
) -> Option<&'p DestinationPlan> {
    plan.destinations
        .iter()
        .find(|planned| covers(&planned.destination))
}

fn refused(what: String, help: impl Into<String>, at: Option<Span>) -> Report {
    let mut diagnostic =
        Diagnostic::new(Code::Command(CommandCode::ReleaseRefused), what).help(help);
    if let Some(at) = at {
        diagnostic = diagnostic.at(at);
    }
    Report::one(diagnostic)
}

/// The text without the entry at `span`, which gives `destination`.
fn without(
    file: FileId,
    text: &str,
    manifest: &Manifest,
    env: Option<&EnvName>,
    (destination, span): (&Destination, Span),
    covers: &dyn Fn(&Destination) -> bool,
) -> Result<String, Report> {
    let entry = layers::order(manifest, env).into_iter().find_map(|layer| {
        let table = layers::files_of(manifest, layer.as_ref())?;
        let (named, _) = table.iter().find(|(_, rule)| rule.span == span)?;
        Some((layer, named.clone()))
    });
    let Some((layer, named)) = entry else {
        return Err(refused(
            format!("the entry of `{destination}` is in no `files` table"),
            "remove what gives it from the workspace, then release it",
            Some(span),
        ));
    };
    if !covers(&named) {
        let below = destination
            .as_str()
            .strip_prefix(named.as_str())
            .and_then(|rest| rest.strip_prefix('/'))
            .unwrap_or(destination.as_str());
        return Err(refused(
            format!("`{destination}` is one file of the tree at `{named}`"),
            format!(
                "add `{below}` to `exclude` of that entry, then release it again; or release `{named}`"
            ),
            Some(span),
        ));
    }
    let root = syntax::parse(file, text).map_err(|diagnostics| {
        Report::new(diagnostics).unwrap_or_else(|| {
            Report::one(Diagnostic::new(
                Code::File(FileCode::TomlSyntax),
                "invalid TOML",
            ))
        })
    })?;
    let deletion =
        Document::new(text, &root).deletion(&files_table_path(layer.as_ref()), named.as_str())?;
    apply_edits(text, vec![deletion])
}
