//! Spec: docs/spec/manifest.md
//!
//! The merged home tree.

use super::listing::{WorkspaceListing, lossy};
use super::pattern::excluded;
use super::stack::{HomeFile, Interner, Layers};
use crate::diag::{Code, Diagnostic, FileCode};
use crate::model::Manifest;
use crate::names::{Destination, Glob, RelPath};
use gripsack_kernel::overlay::{EntryKind, OverlayClaim, resolve_overlay_sorted};
use std::collections::BTreeMap;

/// Fold exact-destination home tree leaves across layers via `resolve_overlay`.
pub(super) fn merge_home_tree(
    interner: &mut Interner,
    files: Vec<(Destination, HomeFile)>,
) -> BTreeMap<Destination, HomeFile> {
    let mut claims: Vec<OverlayClaim> = files
        .iter()
        .enumerate()
        .filter_map(|(index, (destination, file))| {
            let exact = interner.path(destination.as_str());
            Some(OverlayClaim {
                path: exact.clone(),
                case_key: exact,
                layer: file.layer,
                kind: EntryKind::TreeLeaf,
                payload: u32::try_from(index).ok()?,
            })
        })
        .collect();
    claims.sort_by(|a, b| {
        a.case_key
            .cmp(&b.case_key)
            .then_with(|| a.payload.cmp(&b.payload))
    });
    let Ok(won) = resolve_overlay_sorted(&claims) else {
        return BTreeMap::new();
    };
    let mut tree = BTreeMap::new();
    for entry in won {
        if let Some((destination, file)) = usize::try_from(entry.payload)
            .ok()
            .and_then(|i| files.get(i))
        {
            tree.insert(destination.clone(), file.clone());
        }
    }
    tree
}

/// Every file of the home trees of the environment's layers, by layer.
pub(super) fn home_files(
    m: &Manifest,
    layers: &Layers,
    listing: &WorkspaceListing,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<(Destination, HomeFile)> {
    let exclude: Vec<&Glob> = m.home().exclude.iter().map(|glob| &glob.value).collect();
    let mut found = Vec::new();
    for (path, leaf) in &listing.leaves {
        let Some(slash) = path.iter().position(|byte| *byte == b'/') else {
            continue;
        };
        let (Some(top), Some(rest)) = (path.get(..slash), path.get(slash.saturating_add(1)..))
        else {
            continue;
        };
        let Some(layer) = layers.of_tree(top) else {
            continue;
        };
        let invalid = |why: &str| {
            Diagnostic::new(
                Code::File(FileCode::InvalidPath),
                format!("`{}` cannot be deployed: {why}", lossy(path)),
            )
            .help("rename the file, or leave it out with `exclude` under `[home]`")
        };
        let (Ok(rest), Ok(whole)) = (std::str::from_utf8(rest), std::str::from_utf8(path)) else {
            diagnostics.push(invalid("its name is not UTF-8"));
            continue;
        };
        if excluded(exclude.iter().copied(), rest) {
            continue;
        }
        match (Destination::new(&format!("~/{rest}")), RelPath::new(whole)) {
            (Ok(destination), Ok(path)) => found.push((
                destination,
                HomeFile {
                    path,
                    leaf: *leaf,
                    layer,
                },
            )),
            (Err(why), _) | (_, Err(why)) => diagnostics.push(invalid(why.0)),
        }
    }
    found
}
