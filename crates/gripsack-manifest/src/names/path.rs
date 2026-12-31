//! Spec: docs/spec/manifest.md
//!
//! Paths, destinations and the globs over them.

use super::{Checked, Invalid};
use std::fmt;

/// One component of a path: not empty, `.` or `..`, no `/`, no NUL, at most
/// 255 bytes.
pub(super) fn component(text: &str) -> Checked<()> {
    match text {
        "" => Err(Invalid("it has an empty component")),
        "." | ".." => Err(Invalid("`.` and `..` are not allowed")),
        _ if text.contains('/') => Err(Invalid("it contains `/`")),
        _ if text.contains('\0') => Err(Invalid("it contains a NUL character")),
        _ if text.len() > 255 => Err(Invalid("a component is longer than 255 bytes")),
        _ => Ok(()),
    }
}

/// A relative path, `/`-separated, every component valid.
fn relative(text: &str) -> Checked<()> {
    if text.is_empty() {
        return Err(Invalid("it is empty"));
    }
    if text.starts_with('/') {
        return Err(Invalid("it must be relative to the workspace"));
    }
    if text.starts_with("~/") || text == "~" {
        return Err(Invalid("it must be relative to the workspace, not to `~`"));
    }
    text.split('/').try_for_each(component)
}

text_newtype!(
    /// A path inside the workspace or inside a tree: relative,
    /// `/`-separated, no empty, `.` or `..` component, no NUL.
    RelPath
);

impl RelPath {
    /// Accepts a workspace-relative path.
    ///
    /// # Errors
    ///
    /// `text` is empty, absolute, starts with `~`, or has an empty, `.` or `..` component, a NUL, or a component longer than 255 bytes.
    pub fn new(text: &str) -> Checked<Self> {
        relative(text).map(|()| RelPath(text.to_owned()))
    }
}

text_newtype!(
    /// The target of an external link (`{ symlink = "/PATH" }`, #613): an
    /// absolute normalized path, or `~/` and a normalized one, kept as text
    /// and never read. No variable or glob is expanded, so none is written.
    ExternalTarget
);

impl ExternalTarget {
    /// Accepts the target of an external link.
    ///
    /// # Errors
    ///
    /// `text` starts with neither `/` nor `~/`, has nothing after it, ends with `/`, or has an empty, `.` or `..` component, a NUL, another `~`, `$` or a glob character.
    pub fn new(text: &str) -> Checked<Self> {
        let Some(rest) = text.strip_prefix("~/").or_else(|| text.strip_prefix('/')) else {
            return Err(Invalid(
                "the target of a link is an absolute path, from `/` or `~/`",
            ));
        };
        if rest.is_empty() {
            return Err(Invalid("it names no entry"));
        }
        if rest.ends_with('/') {
            return Err(Invalid("it ends with `/`"));
        }
        if rest.contains('~') || text.contains('$') {
            return Err(Invalid("only a leading `~/` is expanded: write the path"));
        }
        if text.contains(['*', '?', '[']) {
            return Err(Invalid("a glob is not expanded: write one path"));
        }
        rest.split('/').try_for_each(component)?;
        Ok(ExternalTarget(text.to_owned()))
    }

    /// The path under `~`, when the target is one.
    pub fn under_home(&self) -> Option<&str> {
        self.0.strip_prefix("~/")
    }
}

/// Where a file is deployed: `~/` and a relative path, or an absolute
/// normalized path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Destination(String);

impl Destination {
    /// Accepts a destination.
    ///
    /// # Errors
    ///
    /// `text` does not start with `~/` or `/`, names only a directory, or has an invalid path component.
    pub fn new(text: &str) -> Checked<Self> {
        let rest = if let Some(rest) = text.strip_prefix("~/") {
            rest
        } else if let Some(rest) = text.strip_prefix('/') {
            rest
        } else {
            return Err(Invalid("a destination starts with `~/` or `/`"));
        };
        if rest.is_empty() {
            return Err(Invalid(
                "it names a directory, not a file or tree inside it",
            ));
        }
        rest.split('/').try_for_each(component)?;
        Ok(Destination(text.to_owned()))
    }

    /// The destination as written.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The path under `~`, when the destination is one.
    pub fn under_home(&self) -> Option<&str> {
        self.0.strip_prefix("~/")
    }

    /// The spelling that two destinations share when they differ only in
    /// case: they are one destination on every machine.
    pub fn folded(&self) -> String {
        self.0.to_lowercase()
    }
}

impl fmt::Display for Destination {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

text_newtype!(
    /// A glob: `*` is any run, `?` is one byte, all else is literal. Over a
    /// path `*` and `?` stop at `/`, and a component `**` matches any number
    /// of components.
    Glob
);

impl Glob {
    /// A glob over one name, such as a release asset's.
    ///
    /// # Errors
    ///
    /// `text` is empty, or contains `/` or NUL.
    pub fn name(text: &str) -> Checked<Self> {
        if text.is_empty() {
            return Err(Invalid("it is empty"));
        }
        if text.contains('/') {
            return Err(Invalid("a name has no `/`"));
        }
        if text.contains('\0') {
            return Err(Invalid("it contains a NUL character"));
        }
        Ok(Glob(text.to_owned()))
    }

    /// A glob over relative paths.
    ///
    /// # Errors
    ///
    /// `text` is not a relative path, or has a component that holds `**` and is not `**`.
    pub fn path(text: &str) -> Checked<Self> {
        relative(text)?;
        if text
            .split('/')
            .any(|part| part.contains("**") && part != "**")
        {
            return Err(Invalid("`**` must be a whole component, as in `**/NAME`"));
        }
        Ok(Glob(text.to_owned()))
    }

    /// A glob over deployed destinations (`~/…` or `/…`).
    ///
    /// # Errors
    ///
    /// `text` does not start with `~/` or `/`, names only a directory, has an
    /// invalid path component, or has a component that holds `**` and is not `**`.
    pub fn destination(text: &str) -> Checked<Self> {
        let rest = if let Some(rest) = text.strip_prefix("~/") {
            rest
        } else if let Some(rest) = text.strip_prefix('/') {
            rest
        } else {
            return Err(Invalid("a destination glob starts with `~/` or `/`"));
        };
        if rest.is_empty() {
            return Err(Invalid("it names a directory, not a destination inside it"));
        }
        rest.split('/').try_for_each(component)?;
        if rest
            .split('/')
            .any(|part| part.contains("**") && part != "**")
        {
            return Err(Invalid("`**` must be a whole component, as in `**/NAME`"));
        }
        Ok(Glob(text.to_owned()))
    }
}
