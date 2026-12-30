//! Spec: docs/spec/manifest.md
//!
//! `[mirrors]` and `[environments.NAME.mirrors]`: an upstream prefix and the
//! prefix to fetch from instead.

use super::Lower;
use crate::diag::{Code, Diagnostic, FileCode, Spanned};
use crate::model::Map;
use crate::names::UrlPrefix;
use crate::syntax::Table;

pub(super) fn lower(
    l: &mut Lower,
    table: Table,
    place: &str,
) -> Map<UrlPrefix, Spanned<UrlPrefix>> {
    let mut map = Map::new();
    for entry in table.into_entries() {
        let span = entry.value.span;
        let upstream = prefix(l, &entry.key, "the upstream prefix");
        let mirror = l
            .string(entry.value, &format!("a mirror in {place}"))
            .and_then(|text| prefix(l, &text, "the mirror prefix"));
        if let (Some(upstream), Some(mirror)) = (upstream, mirror) {
            map.insert(upstream, Spanned::new(mirror, span));
        }
    }
    map
}

fn prefix(l: &mut Lower, text: &Spanned<String>, what: &str) -> Option<UrlPrefix> {
    match UrlPrefix::new(&text.value) {
        Ok(prefix) => Some(prefix),
        Err(why) => {
            let diagnostic = Diagnostic::new(
                Code::File(FileCode::InvalidMirror),
                format!("{what} `{}` is not valid: {}", text.value, why.0),
            )
            .at(text.span);
            // The one mistake with one right answer: the last `/` is missing.
            let slashed = format!("{}/", text.value);
            l.report(match UrlPrefix::new(&slashed) {
                Ok(_) => diagnostic.help(format!("write \"{slashed}\"")),
                Err(_) => diagnostic
                    .help("a mirror rule is `\"https://UPSTREAM/\" = \"https://MIRROR/\"`"),
            });
            None
        }
    }
}
