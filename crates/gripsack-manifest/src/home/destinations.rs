//! Spec: docs/spec/manifest.md
//!
//! One content for each destination, and the refusal of every other.

use super::candidates::{Candidate, CandidateSource};
use super::plan::{Content, DestinationPlan};
use super::stack::{HomeFile, Interner, Layers, Ruled};
use crate::diag::{Code, DeclarationCode, Diagnostic, Span};
use crate::names::{CommandName, Destination, ToolName};
use gripsack_kernel::overlay::{EntryKind, OverlayClaim, OverlayError, resolve_overlay_sorted};

/// `E0128`: a home file that an entry with its own source hides.
fn hidden(
    layers: &Layers,
    destination: &Destination,
    file: &HomeFile,
    entry: &Ruled,
) -> Diagnostic {
    let diagnostic = Diagnostic::new(
        Code::Declaration(DeclarationCode::HiddenHomeFile),
        format!(
            "`{}` is never deployed: the entry of `{destination}` in {} names another source",
            file.path,
            layers.files_table(entry.layer)
        ),
    )
    .at(entry.span);
    if file.layer == entry.layer {
        diagnostic.help(format!(
            "remove `{}`, or write `\"{destination}\" = \"link\"`, `\"copy\"` or `\"block\"` to deploy it",
            file.path
        ))
    } else {
        diagnostic.help(format!(
            "write `\"{destination}\" = \"link\"` in {} to deploy it on that machine",
            layers.files_table(file.layer)
        ))
    }
}

pub(super) fn at(diagnostic: Diagnostic, span: Option<Span>) -> Diagnostic {
    match span {
        Some(span) => diagnostic.at(span),
        None => diagnostic,
    }
}

/// Resolve all home destinations (workspace trees, `[files]` rules, and tool
/// commands) through `gripsack_kernel::overlay::resolve_overlay`.
pub(super) fn resolve_candidates(
    layers: &Layers,
    interner: &mut Interner,
    candidates: Vec<Candidate>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<DestinationPlan> {
    let mut claims: Vec<OverlayClaim> = candidates
        .iter()
        .enumerate()
        .filter_map(|(index, candidate)| claim(interner, index, candidate))
        .collect();

    claims.sort_by(|a, b| {
        a.case_key
            .cmp(&b.case_key)
            .then_with(|| a.payload.cmp(&b.payload))
    });
    let candidate = |payload: u32| {
        usize::try_from(payload)
            .ok()
            .and_then(|i| candidates.get(i))
    };
    let won = loop {
        let dropped = match resolve_overlay_sorted(&claims) {
            Ok(won) => break won,
            Err(OverlayError::HiddenLeaf { leaf, rule }) => {
                if let (Some(leaf_cand), Some(rule_cand)) = (candidate(leaf), candidate(rule)) {
                    diagnostics.extend(hidden_leaf(layers, leaf_cand, rule_cand));
                }
                leaf
            }
            Err(OverlayError::PathClash { first, second }) => {
                match (candidate(first), candidate(second)) {
                    (Some(a), Some(b)) => path_clash((first, a), (second, b), diagnostics),
                    _ => second,
                }
            }
        };
        let before = claims.len();
        claims.retain(|claim| claim.payload != dropped);
        if claims.len() == before {
            break Vec::new();
        }
    };

    let mut destinations: Vec<DestinationPlan> = won
        .into_iter()
        .filter_map(|entry| candidate(entry.payload).map(|candidate| candidate.plan.clone()))
        .collect();
    destinations.sort_by(|a, b| a.destination.cmp(&b.destination));
    destinations
}

/// What the kernel is told of the candidate at `index`.
fn claim(interner: &mut Interner, index: usize, candidate: &Candidate) -> Option<OverlayClaim> {
    let exact = interner.path(candidate.plan.destination.as_str());
    let folded = interner.path(&candidate.plan.destination.folded());
    let kind = match candidate.source {
        CandidateSource::TreeLeaf(_) => EntryKind::TreeLeaf,
        CandidateSource::FileRule(_) => EntryKind::FileRule {
            whole_dir: matches!(candidate.plan.content, Content::WholeTree { .. }),
        },
        CandidateSource::Command { .. } => EntryKind::Command,
    };
    Some(OverlayClaim {
        path: exact,
        case_key: folded,
        layer: candidate.layer,
        kind,
        payload: u32::try_from(index).ok()?,
    })
}

/// A home file that a `[files]` entry hides, or that lies inside a
/// whole-directory link.
fn hidden_leaf(
    layers: &Layers,
    leaf_cand: &Candidate,
    rule_cand: &Candidate,
) -> Option<Diagnostic> {
    let (CandidateSource::TreeLeaf(file), CandidateSource::FileRule(entry)) =
        (&leaf_cand.source, &rule_cand.source)
    else {
        return None;
    };
    if leaf_cand.plan.destination == rule_cand.plan.destination {
        return Some(hidden(layers, &rule_cand.plan.destination, file, entry));
    }
    Some(
        Diagnostic::new(
            Code::Declaration(DeclarationCode::DestinationClash),
            format!(
                "`{}` (from `{}`) lies inside whole-directory link `{}`",
                leaf_cand.plan.destination, file.path, rule_cand.plan.destination
            ),
        )
        .at(entry.span)
        .help(format!(
            "remove `{}` (or exclude it under `[home]`), or remove `whole = true` on `{}`",
            file.path, rule_cand.plan.destination
        )),
    )
}

/// Reports why two candidates cannot both be deployed and says which claim
/// is dropped.
fn path_clash(
    (first, a): (u32, &Candidate),
    (second, b): (u32, &Candidate),
    diagnostics: &mut Vec<Diagnostic>,
) -> u32 {
    let a_folded = a.plan.destination.folded();
    let b_folded = b.plan.destination.folded();
    if a.plan.destination == b.plan.destination {
        match (&a.source, &b.source) {
            (CandidateSource::Command { command, tool }, _) => {
                diagnostics.push(at(
                    command_clash(&a.plan.destination, command, tool),
                    b.plan.span,
                ));
                first
            }
            (_, CandidateSource::Command { command, tool }) => {
                diagnostics.push(at(
                    command_clash(&b.plan.destination, command, tool),
                    a.plan.span,
                ));
                second
            }
            _ => second,
        }
    } else if a_folded == b_folded {
        let (early, late, drop_id) = if a.plan.destination <= b.plan.destination {
            (a, b, second)
        } else {
            (b, a, first)
        };
        diagnostics.push(case_clash(early, late));
        drop_id
    } else {
        let (outer, inner, drop_id) = if a_folded.len() <= b_folded.len() {
            (a, b, second)
        } else {
            (b, a, first)
        };
        diagnostics.push(nested_clash(outer, inner));
        drop_id
    }
}

/// An entry at the destination of a command.
fn command_clash(destination: &Destination, command: &CommandName, tool: &ToolName) -> Diagnostic {
    Diagnostic::new(
        Code::Declaration(DeclarationCode::DestinationClash),
        format!("`{destination}` is given twice: it is the command `{command}` of `{tool}`"),
    )
    .help(format!(
        "remove the entry, or expose the command under another name with `bin` in `{tool}`"
    ))
}

fn case_clash(early: &Candidate, late: &Candidate) -> Diagnostic {
    at(
        Diagnostic::new(
            Code::Declaration(DeclarationCode::DestinationClash),
            format!(
                "`{}` and `{}` differ only in case and are one destination",
                early.plan.destination, late.plan.destination
            ),
        )
        .note("the file is written on one filesystem and applied on another, which may fold case")
        .help("rename one of the two"),
        late.plan.span.or(early.plan.span),
    )
}

fn nested_clash(outer: &Candidate, inner: &Candidate) -> Diagnostic {
    at(
        Diagnostic::new(
            Code::Declaration(DeclarationCode::DestinationClash),
            format!(
                "`{}` lies inside `{}`, which is a destination itself",
                inner.plan.destination, outer.plan.destination
            ),
        )
        .help("a destination is a file or a link, never a directory with destinations below it: remove one of the two"),
        inner.plan.span.or(outer.plan.span),
    )
}
