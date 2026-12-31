//! Spec: docs/spec/manifest.md
//!
//! `[tools]` and `[environments.NAME.tools]`. The short form
//! `"KIND:LOCATION[@VERSION]"` and the table form lower to the same `Tool`.

use super::{Lower, invalid};
use crate::diag::{Code, FileCode, Spanned};
use crate::model::{Map, Tool};
use crate::names::{ToolName, VersionKind};
use crate::syntax::{Table, Value};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Github,
    Conda,
    Git,
    Url,
    Path,
    Editable,
}

const KINDS: [(&str, Kind); 6] = [
    ("github", Kind::Github),
    ("conda", Kind::Conda),
    ("git", Kind::Git),
    ("url", Kind::Url),
    ("path", Kind::Path),
    ("editable", Kind::Editable),
];

const SOURCES: &str = "`github:`, `conda:`, `git:`, `url:`, `path:` and `editable:`";

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Github => "github",
            Kind::Conda => "conda",
            Kind::Git => "git",
            Kind::Url => "url",
            Kind::Path => "path",
            Kind::Editable => "editable",
        }
    }

    fn version(self) -> Option<VersionKind> {
        match self {
            Kind::Github => Some(VersionKind::Release),
            Kind::Conda => Some(VersionKind::Conda),
            Kind::Git => Some(VersionKind::GitRef),
            Kind::Url | Kind::Path | Kind::Editable => None,
        }
    }

    /// Whether a key of the table form applies to this source, and the
    /// sources it does apply to.
    fn takes(self, key: &str) -> (bool, &'static str) {
        match key {
            "version" => (
                self.version().is_some(),
                "`github`, `conda` and `git` tools",
            ),
            "asset" | "host" => (self == Kind::Github, "`github` tools"),
            "with" | "channels" => (self == Kind::Conda, "`conda` tools"),
            "glibc" => (
                matches!(self, Kind::Conda | Kind::Github | Kind::Url),
                "`conda`, `github` and `url` tools",
            ),
            _ => (true, "every tool"),
        }
    }
}

pub(super) fn lower(l: &mut Lower, table: Table) -> Map<ToolName, Spanned<Tool>> {
    let mut map = Map::new();
    for entry in table.into_entries() {
        let span = entry.value.span;
        let name = name(l, &entry.key);
        let mark = l.mark();
        let tool = match entry.value.value {
            Value::String(text) => short(l, &Spanned::new(text, span)),
            Value::Table(table) => long(l, table, &entry.key.value),
            Value::Integer(_)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Datetime(_)
            | Value::Array(_) => {
                l.wrong_type(
                    &entry.value,
                    &format!("the tool `{}`", entry.key.value),
                    "a string such as \"github:OWNER/REPO\" or a table",
                );
                None
            }
        };
        let launching = std::mem::take(&mut l.launching);
        if !launching.is_empty() {
            l.launcher_refs.insert(span, launching);
        }
        if let (Some(name), Some(tool), true) = (name, tool, l.clean_since(mark)) {
            map.insert(name, Spanned::new(tool, span));
        }
    }
    map
}

/// A tool's name. Another layer may declare the same one: the later layer
/// supplies it, and each declaration has its own pin (docs/spec/lock.md).
fn name(l: &mut Lower, key: &Spanned<String>) -> Option<ToolName> {
    match ToolName::new(&key.value) {
        Ok(name) => {
            l.declared.entry(key.value.clone()).or_insert(key.span);
            Some(name)
        }
        Err(why) => {
            l.report(invalid(
                Code::File(FileCode::InvalidName),
                "tool name",
                key,
                why,
            ));
            None
        }
    }
}

mod bin;
mod launcher;
mod long;
mod parts;
mod short;

use long::long;
pub(crate) use short::git_ref;
use short::short;
