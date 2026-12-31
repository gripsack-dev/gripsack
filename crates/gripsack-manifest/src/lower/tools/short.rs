//! Spec: docs/spec/manifest.md
//!
//! `"KIND:LOCATION[@VERSION]"`, and the location and version of either form.

use super::{KINDS, Kind, SOURCES};
use crate::diag::{Code, Diagnostic, FileCode, Span, Spanned};
use crate::lower::{Lower, invalid};
use crate::model::{Source, Tool};
use crate::names::{GitUrl, HttpsUrl, Owner, PackageName, RelPath, Repo, VersionKind, VersionReq};

/// `"KIND:LOCATION[@VERSION]"`.
pub(super) fn short(l: &mut Lower, text: &Spanned<String>) -> Option<Tool> {
    let malformed = |message: String| {
        Diagnostic::new(Code::File(FileCode::UnknownSource), message)
            .at(text.span)
            .help(format!(
                "write \"KIND:LOCATION\" or \"KIND:LOCATION@VERSION\"; the sources are {SOURCES}"
            ))
    };
    let Some((kind_name, rest)) = text.value.split_once(':') else {
        l.report(malformed(format!(
            "`{}` does not name a source",
            text.value
        )));
        return None;
    };
    let Some(kind) = KINDS
        .iter()
        .find(|(name, _)| *name == kind_name)
        .map(|(_, kind)| *kind)
    else {
        let suggestion = crate::diag::did_you_mean(kind_name, KINDS.iter().map(|(name, _)| *name));
        let help = match suggestion {
            Some(scheme) => format!(
                "did you mean `{scheme}:`?; write \"KIND:LOCATION\" or \"KIND:LOCATION@VERSION\"; the sources are {SOURCES}"
            ),
            None => format!(
                "write \"KIND:LOCATION\" or \"KIND:LOCATION@VERSION\"; the sources are {SOURCES}"
            ),
        };
        l.report(
            Diagnostic::new(
                Code::File(FileCode::UnknownSource),
                format!("unknown source `{kind_name}:`"),
            )
            .at(text.span)
            .help(help),
        );
        return None;
    };
    let (location, version) = match kind {
        Kind::Github | Kind::Conda => match rest.split_once('@') {
            Some((location, version)) => (location, Some(version)),
            None => (rest, None),
        },
        Kind::Git => git_ref(rest),
        Kind::Url | Kind::Path | Kind::Editable => (rest, None),
    };
    let source = source(l, kind, location, text.span);
    let version = match version {
        Some(version) => Some(self::version(l, kind, version, text.span)?),
        None => None,
    };
    Some(Tool {
        source: source?,
        version,
        asset: None,
        bin: None,
        with: Vec::new(),
        channels: Vec::new(),
        glibc: None,
    })
}

/// Splits `URL[@REF]`: the ref follows the last `@` of the URL's path, so the
/// user of `ssh://git@host/…` is not taken for one.
pub(crate) fn git_ref(rest: &str) -> (&str, Option<&str>) {
    let path_start = rest
        .find("://")
        .and_then(|scheme| {
            let after = scheme.saturating_add(3);
            rest.get(after..)?
                .find('/')
                .map(|slash| after.saturating_add(slash))
        })
        .unwrap_or(rest.len());
    let (head, path) = rest.split_at(path_start);
    match path.rfind('@') {
        Some(at) => {
            let (location, version) = rest.split_at(head.len().saturating_add(at));
            (location, version.strip_prefix('@'))
        }
        None => (rest, None),
    }
}

/// The source named by `location`, at `span`.
pub(super) fn source(l: &mut Lower, kind: Kind, location: &str, span: Span) -> Option<Source> {
    let text = Spanned::new(location.to_owned(), span);
    let in_table = "; in a table, the version is `version = \"…\"`";
    let hint = |form: &str| {
        if location.contains('@') {
            format!("write {form}{in_table}")
        } else {
            format!("write {form}")
        }
    };
    let checked = match kind {
        Kind::Github => location
            .split_once('/')
            .ok_or(crate::names::Invalid("it is not `OWNER/REPO`"))
            .and_then(|(owner, repo)| {
                Ok(Source::Github {
                    host: None,
                    owner: Owner::new(owner)?,
                    repo: Repo::new(repo)?,
                })
            })
            .map_err(|why| {
                invalid(
                    Code::File(FileCode::UnknownSource),
                    "GitHub repository",
                    &text,
                    why,
                )
                .help(hint("`github:OWNER/REPO`"))
            }),
        Kind::Conda => PackageName::new(location)
            .map(|package| Source::Conda { package })
            .map_err(|why| {
                invalid(
                    Code::File(FileCode::UnknownSource),
                    "Conda package",
                    &text,
                    why,
                )
                .help(hint("`conda:PACKAGE`"))
            }),
        Kind::Git => GitUrl::new(location)
            .map(|url| Source::Git { url })
            .map_err(|why| {
                invalid(Code::File(FileCode::UnknownSource), "Git URL", &text, why)
                    .help("write `git:https://HOST/PATH` or `git:ssh://USER@HOST/PATH`")
            }),
        Kind::Url => HttpsUrl::new(location).map(Source::Url).map_err(|why| {
            invalid(
                Code::File(FileCode::UnknownSource),
                "download URL",
                &text,
                why,
            )
            .help("write `url:https://HOST/PATH`")
        }),
        Kind::Path => RelPath::new(location).map(Source::Path).map_err(|why| {
            invalid(Code::File(FileCode::InvalidPath), "path", &text, why)
                .help("write `path:DIR`, a directory inside the workspace")
        }),
        Kind::Editable => RelPath::new(location).map(Source::Editable).map_err(|why| {
            invalid(Code::File(FileCode::InvalidPath), "path", &text, why)
                .help("write `editable:DIR`, a directory inside the workspace")
        }),
    };
    match checked {
        Ok(source) => Some(source),
        Err(diagnostic) => {
            l.report(diagnostic);
            None
        }
    }
}

pub(super) fn version(l: &mut Lower, kind: Kind, text: &str, span: Span) -> Option<VersionReq> {
    let version_kind = kind.version()?;
    let what = match version_kind {
        VersionKind::Release => "release version",
        VersionKind::Conda => "Conda version",
        VersionKind::GitRef => "Git ref",
    };
    match VersionReq::new(version_kind, text) {
        Ok(version) => Some(version),
        Err(why) => {
            l.report(invalid(
                Code::File(FileCode::InvalidVersion),
                what,
                &Spanned::new(text.to_owned(), span),
                why,
            ));
            None
        }
    }
}
