//! Spec: docs/spec/manifest.md
//!
//! `url = { PATH = "URL", … }`: a tool made of parts.

use crate::diag::{Code, DeclarationCode, Diagnostic, FileCode, Span};
use crate::lower::{Lower, invalid};
use crate::model::{Map, Source};
use crate::names::{HttpsUrl, RelPath};
use crate::syntax::Table;

/// `url = { PATH = "URL", … }`: a tool made of parts (#633). Each path is a
/// `RelPath` (`E0106`) and each URL an `https` one (`E0104`); two paths
/// where one is the other or lies inside it, ASCII case ignored, cannot
/// share one tree (`E0129`, at the second, by the kernel's `parts::clash`,
/// the decision the store makes); an empty table is `E0103`.
pub(super) fn parts(l: &mut Lower, table: Table) -> Option<Source> {
    let span = table.span;
    let entries = table.into_entries();
    if entries.is_empty() {
        l.report(
            Diagnostic::new(Code::File(FileCode::WrongType), "`url` names no part")
                .at(span)
                .help("map each path in the tool's tree to its URL, as in `url = { \"font.ttf\" = \"https://HOST/font.ttf\" }`, or write one URL as a string"),
        );
        return None;
    }
    let mut parts = Map::new();
    let mut ids: std::collections::BTreeMap<String, u32> = std::collections::BTreeMap::new();
    let mut placed: Vec<(String, Span, RelPath, Option<HttpsUrl>)> = Vec::new();
    let mut claims: Vec<gripsack_kernel::overlay::OverlayClaim> = Vec::new();
    let mut clean = true;
    for entry in entries {
        let path = match RelPath::new(&entry.key.value) {
            Ok(path) => Some(path),
            Err(why) => {
                l.report(
                    invalid(
                        Code::File(FileCode::InvalidPath),
                        "part path",
                        &entry.key,
                        why,
                    )
                    .help("write a path inside the tool's tree, as in \"fonts/Regular.ttf\""),
                );
                None
            }
        };
        let url = l
            .string(entry.value, &format!("the URL of `{}`", entry.key.value))
            .and_then(|text| match HttpsUrl::new(&text.value) {
                Ok(url) => Some(url),
                Err(why) => {
                    l.report(
                        invalid(
                            Code::File(FileCode::UnknownSource),
                            "download URL",
                            &text,
                            why,
                        )
                        .help("write `https://HOST/PATH`"),
                    );
                    None
                }
            });
        let Some(path) = path else {
            clean = false;
            continue;
        };
        let mut intern = |part: &str| {
            if let Some(&id) = ids.get(part) {
                return id;
            }
            let id = u32::try_from(ids.len()).unwrap_or(u32::MAX);
            ids.insert(part.to_owned(), id);
            id
        };
        let exact: Vec<u32> = path.as_str().split('/').map(&mut intern).collect();
        let folded: Vec<u32> = path
            .as_str()
            .split('/')
            .map(|component| intern(&component.to_ascii_lowercase()))
            .collect();
        let payload = u32::try_from(placed.len()).unwrap_or(u32::MAX);
        claims.push(gripsack_kernel::overlay::OverlayClaim {
            path: exact,
            case_key: folded,
            layer: 0,
            kind: gripsack_kernel::overlay::EntryKind::Part,
            payload,
        });
        placed.push((entry.key.value.clone(), entry.key.span, path, url));
    }
    claims.sort_by(|a, b| {
        a.case_key
            .cmp(&b.case_key)
            .then_with(|| a.payload.cmp(&b.payload))
    });
    let mut dropped: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    loop {
        match gripsack_kernel::overlay::resolve_overlay_sorted(&claims) {
            Ok(_) => break,
            Err(gripsack_kernel::overlay::OverlayError::PathClash { first, second }) => {
                let (earlier, later) = if first <= second {
                    (first, second)
                } else {
                    (second, first)
                };
                if let (
                    Some((first_name, first_span, _, _)),
                    Some((second_name, second_span, _, _)),
                ) = (
                    usize::try_from(earlier).ok().and_then(|i| placed.get(i)),
                    usize::try_from(later).ok().and_then(|i| placed.get(i)),
                ) {
                    l.report(
                        Diagnostic::new(
                            Code::Declaration(DeclarationCode::DestinationClash),
                            format!(
                                "the parts `{first_name}` and `{second_name}` cannot share one tree"
                            ),
                        )
                        .at(*second_span)
                        .label(*first_span, "the other part")
                        .note("one is the other or lies inside it, with case ignored: the tree is written on one filesystem and unpacked on another, which may fold case")
                        .help("give each part a path of its own, beside the others"),
                    );
                }
                clean = false;
                dropped.insert(later);
                let before = claims.len();
                claims.retain(|claim| claim.payload != later);
                if claims.len() == before {
                    break;
                }
            }
            Err(gripsack_kernel::overlay::OverlayError::HiddenLeaf { .. }) => break,
        }
    }
    for (index, (_, _, path, url)) in placed.into_iter().enumerate() {
        if let Ok(payload) = u32::try_from(index)
            && dropped.contains(&payload)
        {
            continue;
        }
        match url {
            Some(url) => {
                parts.insert(path, url);
            }
            None => clean = false,
        }
    }
    clean.then_some(Source::UrlParts(parts))
}
