//! Spec: docs/spec/manifest.md
//!
//! `[defaults]`: `libc` and `glibc`.

use super::{Lower, invalid};
use crate::diag::{Code, Diagnostic, FileCode, Spanned};
use crate::model::{Defaults, Libc};
use crate::names::Version;
use crate::syntax::Node;

pub(super) fn lower(l: &mut Lower, node: Option<Node>) -> Defaults {
    let mut defaults = Defaults {
        libc: None,
        glibc: None,
    };
    let Some(mut table) = node.and_then(|node| l.table(node, "`defaults`")) else {
        return defaults;
    };
    if let Some(text) = table
        .take("libc")
        .and_then(|entry| l.string(entry.value, "`libc`"))
    {
        match text.value.as_str() {
            "musl" => defaults.libc = Some(Spanned::new(Libc::Musl, text.span)),
            "gnu" => defaults.libc = Some(Spanned::new(Libc::Gnu, text.span)),
            _ => l.report(
                Diagnostic::new(
                    Code::File(FileCode::WrongType),
                    format!(
                        "`libc` must be \"musl\" or \"gnu\", found \"{}\"",
                        text.value
                    ),
                )
                .at(text.span)
                .help("write `libc = \"musl\"` or `libc = \"gnu\"`"),
            ),
        }
    }
    if let Some(entry) = table.take("glibc") {
        defaults.glibc = glibc(l, entry.value);
    }
    l.unknown(table, "`[defaults]`", "`libc` and `glibc`");
    defaults
}

/// A `glibc` value: of `[defaults]` or of an environment.
pub(super) fn glibc(l: &mut Lower, node: Node) -> Option<Spanned<Version>> {
    let text = l.string(node, "`glibc`")?;
    match Version::new(&text.value) {
        Ok(version) => Some(Spanned::new(version, text.span)),
        Err(why) => {
            l.report(
                invalid(
                    Code::File(FileCode::InvalidVersion),
                    "glibc version",
                    &text,
                    why,
                )
                .help("write the glibc the lock is made for, as in `glibc = \"2.28\"`"),
            );
            None
        }
    }
}
