//! Spec: docs/spec/authoring.md
//!
//! How keys, strings, headers and refusals are written.

use crate::diag::{Code, CommandCode, Diagnostic, Span};

fn is_bare_toml_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[tauten::pure]
pub(crate) fn format_key(key: &str) -> String {
    if is_bare_toml_key(key) {
        key.to_owned()
    } else {
        toml_string(key)
    }
}

#[tauten::pure]
pub(super) fn format_table_header(path: &[String]) -> String {
    let joined: Vec<String> = path.iter().map(|p| format_key(p)).collect();
    format!("[{}]", joined.join("."))
}

#[tauten::pure]
pub(crate) fn toml_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len().saturating_add(2));
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_ascii_control() => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub(super) fn uneditable(header: &str, why: &str, manual: &str, span: Option<Span>) -> Diagnostic {
    let diag = Diagnostic::new(
        Code::Command(CommandCode::UneditableTable),
        format!("cannot edit `{header}` in place: {why}"),
    )
    .help(format!("edit `gripsack.toml` by hand:\n{manual}"));
    match span {
        Some(s) => diag.at(s),
        None => diag,
    }
}
