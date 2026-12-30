//! Spec: docs/spec/lock.md
//!
//! `[tool.linux-x86_64]`: the facts of a block.

use super::block::Block;
use super::launch::launchers;
use crate::diag::Span;
use crate::lock::model::{Package, Part, Platform};
use crate::model::Map;
use crate::names::{CommandName, HttpsUrl, RelPath, Sha256, Version};
use crate::syntax::{Table, Value};
use std::collections::BTreeMap;

/// The keys of a platform table.
pub(super) const FACTS: [&str; 11] = [
    "url",
    "asset_id",
    "sha256",
    "tree",
    "strip",
    "bin",
    "launch",
    "glibc",
    "host_libraries",
    "packages",
    "part",
];

pub(super) fn platform(block: &mut Block, mut table: Table) -> Platform {
    let url = block.string(&mut table, "url");
    let url = block.checked(url, "download URL", HttpsUrl::new);
    let asset_id = block.number(&mut table, "asset_id").map(|id| id.value);
    let sha256 = block.string(&mut table, "sha256");
    let sha256 = block.checked(sha256, "SHA-256", Sha256::new);
    let tree = block.string(&mut table, "tree");
    let tree = block.checked(tree, "tree digest", Sha256::new);
    let strip = block.number(&mut table, "strip").and_then(|strip| {
        let levels = u32::try_from(strip.value).ok();
        if levels.is_none() {
            block.refuse(
                format!(
                    "`strip` in the lock entry of `{}` is not a number of directory levels",
                    block.name
                ),
                strip.span,
            );
        }
        levels
    });
    let bin = commands(block, &mut table);
    let launch = launchers(block, &mut table, &bin);
    let glibc = block.string(&mut table, "glibc");
    let glibc = block.checked(glibc, "glibc version", Version::new);
    let host_libraries = block
        .strings(&mut table, "host_libraries")
        .unwrap_or_default()
        .into_iter()
        .map(|library| library.value)
        .collect();
    let packages = packages(block, &mut table);
    let parts = parts(block, &mut table);
    Platform {
        url,
        asset_id,
        sha256,
        tree,
        strip,
        bin,
        launch,
        glibc,
        host_libraries,
        packages,
        parts,
    }
}

/// `bin = { COMMAND = "PATH" }`.
fn commands(block: &mut Block, table: &mut Table) -> BTreeMap<CommandName, RelPath> {
    let mut commands = BTreeMap::new();
    let Some(written) = block.table(table, "bin") else {
        return commands;
    };
    for entry in written.into_entries() {
        let command = block.checked(Some(entry.key), "command name", CommandName::new);
        let path = block.text(entry.value, "bin");
        let path = block.checked(path, "path inside the tool", RelPath::new);
        if let (Some(command), Some(path)) = (command, path) {
            commands.insert(command, path);
        }
    }
    commands
}

/// `packages = [{ name, version, build, url, sha256 }, …]`.
pub(super) fn packages(block: &mut Block, table: &mut Table) -> Vec<Package> {
    let Some(node) = table.take("packages").map(|entry| entry.value) else {
        return Vec::new();
    };
    let Value::Array(items) = node.value else {
        block.wrong_type(&node, "packages", "an array of tables");
        return Vec::new();
    };
    let mut packages = Vec::new();
    for item in items {
        let span = item.span;
        let Value::Table(mut package) = item.value else {
            block.wrong_type(&item, "packages", "an array of tables");
            continue;
        };
        let mut field = |block: &mut Block, key: &str| {
            let mark = block.reader.out.len();
            let found = block.string(&mut package, key);
            if found.is_none() && block.reader.out.len() == mark {
                block.refuse(
                    format!(
                        "a package in the lock entry of `{}` has no `{key}`",
                        block.name
                    ),
                    span,
                );
            }
            found
        };
        let name = field(block, "name");
        let version = field(block, "version");
        let build = field(block, "build");
        let url = field(block, "url");
        let sha256 = field(block, "sha256");
        let url = block.checked(url, "package URL", HttpsUrl::new);
        let sha256 = block.checked(sha256, "SHA-256", Sha256::new);
        if let (Some(name), Some(version), Some(build), Some(url), Some(sha256)) =
            (name, version, build, url, sha256)
        {
            packages.push(Package {
                name: name.value,
                version: version.value,
                build: build.value,
                url,
                sha256,
            });
        }
    }
    packages
}

/// `[[tool.linux-x86_64.part]]`: `path`, `url`, `sha256`, `strip`, in
/// ascending order of path whatever order they were written in.
pub(super) fn parts(block: &mut Block, table: &mut Table) -> Vec<Part> {
    let Some(node) = table.take("part").map(|entry| entry.value) else {
        return Vec::new();
    };
    let Value::Array(items) = node.value else {
        block.wrong_type(&node, "part", "an array of tables");
        return Vec::new();
    };
    let mut parts = Vec::new();
    for item in items {
        let span = item.span;
        let Value::Table(mut part) = item.value else {
            block.wrong_type(&item, "part", "an array of tables");
            continue;
        };
        let missing = |block: &mut Block, key: &str| {
            block.refuse(
                format!(
                    "a part in the lock entry of `{}` has no `{key}`",
                    block.name
                ),
                span,
            );
        };
        let mut field = |block: &mut Block, key: &str| {
            let mark = block.reader.out.len();
            let found = block.string(&mut part, key);
            if found.is_none() && block.reader.out.len() == mark {
                missing(block, key);
            }
            found
        };
        let path = field(block, "path");
        let url = field(block, "url");
        let sha256 = field(block, "sha256");
        let path = block.checked(path, "part path", RelPath::new);
        let url = block.checked(url, "download URL", HttpsUrl::new);
        let sha256 = block.checked(sha256, "SHA-256", Sha256::new);
        let mark = block.reader.out.len();
        let strip = block.number(&mut part, "strip");
        if strip.is_none() && block.reader.out.len() == mark {
            missing(block, "strip");
        }
        let strip = strip.and_then(|strip| {
            let levels = u32::try_from(strip.value).ok();
            if levels.is_none() {
                block.refuse(
                    format!(
                        "`strip` of a part in the lock entry of `{}` is not a number of directory levels",
                        block.name
                    ),
                    strip.span,
                );
            }
            levels
        });
        if let (Some(path), Some(url), Some(sha256), Some(strip)) = (path, url, sha256, strip) {
            parts.push(Part {
                path,
                url,
                sha256,
                strip,
            });
        }
    }
    parts.sort_by(|a, b| a.path.cmp(&b.path));
    parts
}

/// The declared source of a tool made of parts, from its parts; a block
/// whose part paths clash cannot be used (`E0202`).
pub(super) fn parts_source(
    block: &mut Block,
    parts: &[Part],
    span: Span,
) -> Option<Map<RelPath, HttpsUrl>> {
    let mut ids: std::collections::BTreeMap<String, u32> = std::collections::BTreeMap::new();
    let mut claims: Vec<gripsack_kernel::overlay::OverlayClaim> = Vec::with_capacity(parts.len());
    for (index, part) in parts.iter().enumerate() {
        let mut intern = |component: &str| {
            if let Some(&id) = ids.get(component) {
                return id;
            }
            let id = u32::try_from(ids.len()).unwrap_or(u32::MAX);
            ids.insert(component.to_owned(), id);
            id
        };
        let exact: Vec<u32> = part.path.as_str().split('/').map(&mut intern).collect();
        let folded: Vec<u32> = part
            .path
            .as_str()
            .split('/')
            .map(|component| intern(&component.to_ascii_lowercase()))
            .collect();
        claims.push(gripsack_kernel::overlay::OverlayClaim {
            path: exact,
            case_key: folded,
            layer: 0,
            kind: gripsack_kernel::overlay::EntryKind::Part,
            payload: u32::try_from(index).unwrap_or(u32::MAX),
        });
    }
    claims.sort_by(|a, b| {
        a.case_key
            .cmp(&b.case_key)
            .then_with(|| a.payload.cmp(&b.payload))
    });
    if let Err(err) = gripsack_kernel::overlay::resolve_overlay_sorted(&claims) {
        let idx = match err {
            gripsack_kernel::overlay::OverlayError::PathClash { first, second } => {
                usize::try_from(first.max(second)).ok()
            }
            gripsack_kernel::overlay::OverlayError::HiddenLeaf { leaf, .. } => {
                usize::try_from(leaf).ok()
            }
        };
        if let Some(part) = idx.and_then(|i| parts.get(i)) {
            block.refuse(
                format!(
                    "the lock entry of `{}` has parts whose paths clash at `{}`",
                    block.name, part.path
                ),
                span,
            );
        } else {
            block.refuse(
                format!(
                    "the lock entry of `{}` has parts whose paths clash",
                    block.name
                ),
                span,
            );
        }
        return None;
    }
    let mut map = Map::new();
    for part in parts {
        map.insert(part.path.clone(), part.url.clone());
    }
    Some(map)
}
