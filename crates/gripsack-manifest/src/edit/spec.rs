//! Spec: docs/spec/authoring.md
//!
//! One command-line `SPEC` and the tool name it gives.

use super::emit::toml_string;
use super::{ParsedSpec, SPEC_HELP};
use crate::diag::{Code, CommandCode, Diagnostic, FileId};
use crate::document::KeyPath;
use crate::model::Source;
use crate::names::{Owner, Repo, ToolName};
use crate::syntax::{self, Value};

/// Parse one command-line `SPEC` (`KIND:LOCATION[@VERSION]` or `OWNER/REPO[@VERSION]`)
/// and derive or validate its [`ToolName`].
///
/// # Errors
///
/// `E0702` when the spec is malformed, uses an unknown kind, has no derived name
/// (`url:` without `--name`), or its name is not a valid [`ToolName`].
pub fn parse_spec(raw: &str, explicit_name: Option<&str>) -> Result<ParsedSpec, Diagnostic> {
    let short = canonical_short(raw)?;
    let synthetic = format!("[tools]\nx = {}\n", toml_string(&short));
    let parsed = crate::read(FileId(0), &synthetic).map_err(|report| {
        let detail = report.diagnostics().first().map_or_else(
            || "invalid tool specification".to_owned(),
            |d| d.message.clone(),
        );
        Diagnostic::new(
            Code::Command(CommandCode::InvalidToolSpec),
            format!("`{raw}` is not a valid tool specification: {detail}"),
        )
        .help(SPEC_HELP)
    })?;
    let key = ToolName::new("x").map_err(|_| {
        Diagnostic::new(
            Code::Command(CommandCode::InvalidToolSpec),
            format!("`{raw}` could not be parsed"),
        )
        .help(SPEC_HELP)
    })?;
    let Some(spanned) = parsed.tools().get(&key) else {
        return Err(Diagnostic::new(
            Code::Command(CommandCode::InvalidToolSpec),
            format!("`{raw}` could not be parsed"),
        )
        .help(SPEC_HELP));
    };
    let tool = spanned.value.clone();
    let name = match explicit_name {
        Some(given) => ToolName::new(given).map_err(|why| {
            Diagnostic::new(
                Code::Command(CommandCode::InvalidToolSpec),
                format!("`{given}` is not a valid tool name: {}", why.0),
            )
            .help("a tool name starts with a lower-case letter or digit and uses only `a-z`, `0-9`, `.`, `_`, `+` and `-`")
        })?,
        None => derive_name(raw, &tool.source)?,
    };
    Ok(ParsedSpec { name, short, tool })
}

fn canonical_short(raw: &str) -> Result<String, Diagnostic> {
    if raw.is_empty() {
        return Err(Diagnostic::new(
            Code::Command(CommandCode::InvalidToolSpec),
            "tool specification cannot be empty",
        )
        .help(SPEC_HELP));
    }
    if let Some((kind, _)) = raw.split_once(':') {
        if matches!(kind, "github" | "conda" | "git" | "url" | "path") {
            return Ok(raw.to_owned());
        }
        return Err(Diagnostic::new(
            Code::Command(CommandCode::InvalidToolSpec),
            format!("unknown source `{kind}:` in `{raw}`"),
        )
        .help(SPEC_HELP));
    }
    let (loc, _) = match raw.split_once('@') {
        Some((loc, ver)) => (loc, Some(ver)),
        None => (raw, None),
    };
    let Some((owner, repo)) = loc.split_once('/') else {
        return Err(Diagnostic::new(
            Code::Command(CommandCode::InvalidToolSpec),
            format!("`{raw}` is not a valid tool specification"),
        )
        .help(SPEC_HELP));
    };
    if Owner::new(owner).is_err() || Repo::new(repo).is_err() {
        return Err(Diagnostic::new(
            Code::Command(CommandCode::InvalidToolSpec),
            format!("`{raw}` is not a valid `OWNER/REPO[@VERSION]` specification"),
        )
        .help(SPEC_HELP));
    }
    Ok(format!("github:{raw}"))
}

fn derive_name(raw: &str, source: &Source) -> Result<ToolName, Diagnostic> {
    let candidate = match source {
        Source::Github { repo, .. } => repo.as_str().to_ascii_lowercase(),
        Source::Conda { package } => package.as_str().to_ascii_lowercase(),
        Source::Git { url } => {
            let text = url.as_str();
            let path = text
                .split_once("://")
                .and_then(|(_, rest)| rest.split_once('/').map(|(_, p)| p))
                .unwrap_or("")
                .trim_end_matches('/');
            let last = path.rsplit('/').next().unwrap_or("");
            let base = last.strip_suffix(".git").unwrap_or(last);
            base.to_ascii_lowercase()
        }
        Source::Path(rel) | Source::Editable(rel) => rel
            .as_str()
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase(),
        Source::Url(_) | Source::UrlParts(_) => {
            return Err(Diagnostic::new(
                Code::Command(CommandCode::InvalidToolSpec),
                format!("`{raw}` has no derived tool name"),
            )
            .help("pass `--name NAME` to name a `url:` tool"));
        }
    };
    ToolName::new(&candidate).map_err(|why| {
        Diagnostic::new(
            Code::Command(CommandCode::InvalidToolSpec),
            format!(
                "cannot derive a valid tool name from `{raw}` (`{candidate}`): {}",
                why.0
            ),
        )
        .help("pass `--name NAME` to choose the tool name")
    })
}

/// A key path as `gripsack.toml` writes it: `editor.theme`, `a."b.c"`.
///
/// # Errors
///
/// `E0707` for a text that is not one key.
pub fn parse_key(raw: &str) -> Result<KeyPath, Diagnostic> {
    let refused = || {
        Diagnostic::new(
            Code::Command(CommandCode::AdoptRefused),
            format!("`{raw}` is not a key"),
        )
        .help("write the names from the top of the file, joined by dots, and quote a name that has one: `editor.\"tab.size\"`")
    };
    let table = syntax::parse(FileId(0), &format!("{raw} = 0\n")).map_err(|_| refused())?;
    let mut path = Vec::new();
    let mut at = &table;
    loop {
        let [entry] = at.entries() else {
            return Err(refused());
        };
        path.push(entry.key.value.clone());
        match &entry.value.value {
            Value::Table(below) => at = below,
            // The value written here, not one the text brought along.
            Value::Integer(_)
                if usize::try_from(entry.value.span.start).ok()
                    == raw.len().checked_add(" = ".len()) =>
            {
                return Ok(path);
            }
            Value::Integer(_)
            | Value::String(_)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Datetime(_)
            | Value::Array(_) => return Err(refused()),
        }
    }
}
