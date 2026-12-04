//! Spec: docs/spec/manifest.md
//!
//! The cross-checks that need the whole file: every `tool = "NAME"` names a
//! tool, and no two layers of one environment spell a destination in two
//! cases. Unique tool names are checked where a tool is declared
//! (`tools.rs`), `extends` where the environments are (`environments.rs`).

use super::Lower;
use crate::diag::{Code, Diagnostic, Span};
use crate::layers;
use crate::model::Manifest;
use std::collections::{BTreeMap, BTreeSet};

/// `E0121`: a reference to a tool the file does not declare, in any
/// environment.
pub(super) fn references(l: &mut Lower) {
    let known: Vec<_> = l.declared.keys().map(|name| format!("`{name}`")).collect();
    let missing: Vec<_> = l
        .references
        .iter()
        .filter(|reference| !l.declared.contains_key(reference.value.as_str()))
        .cloned()
        .collect();
    for reference in missing {
        let diagnostic = Diagnostic::new(
            Code::UnknownTool,
            format!("there is no tool `{}` in this file", reference.value),
        )
        .at(reference.span);
        l.report(if known.is_empty() {
            diagnostic.note("this file declares no tools")
        } else {
            diagnostic.note(format!("the tools are {}", known.join(", ")))
        });
    }
}

/// `E0129`: across the layers of one environment, two spellings of one
/// destination that differ only in case. Within one table it is found when
/// the table is lowered.
pub(super) fn destinations(l: &mut Lower, manifest: &Manifest) {
    let mut reported: BTreeSet<(Span, Span)> = BTreeSet::new();
    for name in manifest.environments.keys() {
        let mut spellings: BTreeMap<String, (&str, Span)> = BTreeMap::new();
        for (destination, rule) in layers::order(manifest, Some(name))
            .iter()
            .filter_map(|layer| layers::files_of(manifest, layer.as_ref()))
            .flat_map(|files| files.iter())
        {
            let written = l.destinations.get(&rule.span).copied().unwrap_or(rule.span);
            match spellings.get(&destination.folded()) {
                Some((spelling, first)) if *spelling != destination.as_str() => {
                    if reported.insert((written, *first)) {
                        l.report(
                            Diagnostic::new(
                                Code::DestinationClash,
                                format!(
                                    "`{destination}` and `{spelling}` differ only in case and are one destination"
                                ),
                            )
                            .at(written)
                            .label(*first, "the spelling of an earlier layer")
                            .note(format!("both are layers of the environment `{name}`"))
                            .help(format!("spell it `{spelling}` in both layers")),
                        );
                    }
                }
                Some(_) => {}
                None => {
                    spellings.insert(destination.folded(), (destination.as_str(), written));
                }
            }
        }
    }
}
