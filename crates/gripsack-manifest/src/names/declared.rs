//! Spec: docs/spec/manifest.md
//!
//! The names a file declares: tools, environments, hooks, commands,
//! variables and the project.

use super::{Checked, Invalid, component, lower_or_digit};
use std::fmt;

/// `[a-z0-9][a-z0-9._+-]*`, at most 64 bytes.
#[tauten::pure]
pub(super) fn name(text: &str) -> Checked<()> {
    let bytes = text.as_bytes();
    match bytes.first() {
        None => return Err(Invalid("it is empty")),
        Some(first) if !lower_or_digit(*first) => {
            return Err(Invalid("it must start with a lower-case letter or a digit"));
        }
        Some(_) => {}
    }
    if bytes.len() > 64 {
        return Err(Invalid("it is longer than 64 bytes"));
    }
    if !bytes
        .iter()
        .all(|byte| lower_or_digit(*byte) || matches!(byte, b'.' | b'_' | b'+' | b'-'))
    {
        return Err(Invalid(
            "only lower-case letters, digits, `.`, `_`, `+` and `-` are allowed",
        ));
    }
    Ok(())
}

text_newtype!(
    /// The name of a tool: `[a-z0-9][a-z0-9._+-]*`, at most 64 bytes.
    ToolName
);

text_newtype!(
    /// The name of an environment: as a tool's, and not `default`.
    EnvName
);

text_newtype!(
    /// The name of a hook: as a tool's.
    HookName
);

text_newtype!(
    /// The prompt name of a project: `[A-Za-z0-9][A-Za-z0-9._+-]*`, at most 64 bytes (`#690`).
    ProjectName
);

impl ProjectName {
    /// Accepts a project prompt name.
    ///
    /// # Errors
    ///
    /// `text` is empty, does not start with an ASCII letter or digit, is longer than 64 bytes, or holds a character other than ASCII letters, digits, `.`, `_`, `+` and `-`.
    pub fn new(text: &str) -> Checked<Self> {
        let bytes = text.as_bytes();
        match bytes.first() {
            None => return Err(Invalid("it is empty")),
            Some(first) if !first.is_ascii_alphanumeric() => {
                return Err(Invalid("it must start with an ASCII letter or a digit"));
            }
            Some(_) => {}
        }
        if bytes.len() > 64 {
            return Err(Invalid("it is longer than 64 bytes"));
        }
        if !bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+' | b'-'))
        {
            return Err(Invalid(
                "only ASCII letters, digits, `.`, `_`, `+` and `-` are allowed",
            ));
        }
        Ok(ProjectName(text.to_owned()))
    }
}

impl ToolName {
    /// Accepts a tool name.
    ///
    /// # Errors
    ///
    /// `text` is empty, does not start with a lower-case letter or a digit, is longer than 64 bytes, or holds a character other than lower-case letters, digits, `.`, `_`, `+` and `-`.
    pub fn new(text: &str) -> Checked<Self> {
        name(text).map(|()| ToolName(text.to_owned()))
    }
}

impl EnvName {
    /// The name that stands for the top-level tables and is never an
    /// environment's own.
    pub const DEFAULT: &'static str = "default";

    /// Accepts an environment name.
    ///
    /// # Errors
    ///
    /// `text` is `default`, or is not a valid tool name.
    pub fn new(text: &str) -> Checked<Self> {
        if text == Self::DEFAULT {
            return Err(Invalid("`default` names the top-level tables"));
        }
        name(text).map(|()| EnvName(text.to_owned()))
    }
}

impl HookName {
    /// Accepts a hook name.
    ///
    /// # Errors
    ///
    /// `text` is not a valid tool name.
    pub fn new(text: &str) -> Checked<Self> {
        name(text).map(|()| HookName(text.to_owned()))
    }
}

text_newtype!(
    /// The name of a command: one path component.
    CommandName
);

impl CommandName {
    /// Accepts a command name.
    ///
    /// # Errors
    ///
    /// `text` is empty, `.` or `..`, contains `/` or NUL, or is longer than 255 bytes.
    pub fn new(text: &str) -> Checked<Self> {
        component(text)?;
        Ok(CommandName(text.to_owned()))
    }
}

text_newtype!(
    /// The name of a variable: `[A-Za-z_][A-Za-z0-9_]*`, not `PATH`.
    VarName
);

impl VarName {
    /// Accepts a variable name.
    ///
    /// # Errors
    ///
    /// `text` is empty, starts with a digit, holds a character other than letters, digits and `_`, or is `PATH`.
    pub fn new(text: &str) -> Checked<Self> {
        let bytes = text.as_bytes();
        match bytes.first() {
            None => return Err(Invalid("it is empty")),
            Some(first) if !(first.is_ascii_alphabetic() || *first == b'_') => {
                return Err(Invalid("it must start with a letter or `_`"));
            }
            Some(_) => {}
        }
        if !bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        {
            return Err(Invalid("only letters, digits and `_` are allowed"));
        }
        if text == "PATH" {
            return Err(Invalid("`PATH` is composed by grip"));
        }
        Ok(VarName(text.to_owned()))
    }
}
