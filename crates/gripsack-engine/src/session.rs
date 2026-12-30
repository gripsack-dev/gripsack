//! Spec: docs/spec/env.md
//!
//! The variables of an environment or a generation as a shell reads them:
//! `env.sh` and `env.fish`, and the quoting `grip env` shares.

/// The variables of an environment for a POSIX shell.
pub const ENV_SH: &str = "env.sh";
/// The variables of an environment for fish.
pub const ENV_FISH: &str = "env.fish";
/// One element of a resolved colon-joined `[env]` list (`#539`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedPart {
    /// A literal string (never contains `:`).
    Literal(String),
    /// A path below `$HOME`, without the leading `~/`.
    UnderHome(String),
}

/// A resolved `[env]` variable value ready for `launch_plan`, `env.sh`,
/// `env.fish`, and `grip env` (`#539`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedVar {
    /// A literal string.
    Literal(String),
    /// A path below `$HOME`, without the leading `~/`.
    UnderHome(String),
    /// Colon-joined parts where at least one is `$HOME`-relative.
    Joined(Vec<ResolvedPart>),
}

/// `'text'` for a POSIX shell.
#[tauten::pure]
pub(crate) fn sh_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// `'text'` for fish.
#[tauten::pure]
pub(crate) fn fish_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\\', r"\\").replace('\'', r"\'"))
}

/// Format one resolved variable value for a shell (`sh` or `fish`).
pub(crate) fn format_resolved(value: &ResolvedVar, quoted: fn(&str) -> String) -> String {
    match value {
        ResolvedVar::Literal(text) => quoted(text),
        ResolvedVar::UnderHome(rest) => format!("\"$HOME\"/{}", quoted(rest)),
        ResolvedVar::Joined(parts) => parts
            .iter()
            .map(|part| match part {
                ResolvedPart::Literal(text) => quoted(text),
                ResolvedPart::UnderHome(rest) => format!("\"$HOME\"/{}", quoted(rest)),
            })
            .collect::<Vec<_>>()
            .join(":"),
    }
}

/// One line per variable; a value under the home directory keeps `$HOME`.
fn script(
    vars: &[(String, ResolvedVar)],
    quoted: fn(&str) -> String,
    line: fn(&str, &str) -> String,
) -> String {
    vars.iter()
        .map(|(name, value)| line(name, &format_resolved(value, quoted)))
        .collect()
}

/// `env.sh` and `env.fish` with `vars`: the session files of an
/// environment and of a generation.
#[tauten::pure]
pub(crate) fn session(vars: &[(String, ResolvedVar)]) -> [(&'static str, String); 2] {
    let sh = script(vars, sh_quoted, |name, value| {
        format!("export {name}={value}\n")
    });
    let fish = script(vars, fish_quoted, |name, value| {
        format!("set -gx {name} {value}\n")
    });
    [(ENV_SH, sh), (ENV_FISH, fish)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_one_word_in_both_shells() {
        let vars = [
            ("PLAIN".to_owned(), ResolvedVar::Literal("a b".into())),
            (
                "QUOTE".to_owned(),
                ResolvedVar::Literal(r"it's a \ here".into()),
            ),
            (
                "CACHE".to_owned(),
                ResolvedVar::UnderHome(".cache/x y".into()),
            ),
        ];
        let sh = script(&vars, sh_quoted, |name, value| {
            format!("export {name}={value}\n")
        });
        assert_eq!(
            sh,
            "export PLAIN='a b'\nexport QUOTE='it'\\''s a \\ here'\nexport CACHE=\"$HOME\"/'.cache/x y'\n"
        );
        let fish = script(&vars, fish_quoted, |name, value| {
            format!("set -gx {name} {value}\n")
        });
        assert_eq!(
            fish,
            "set -gx PLAIN 'a b'\nset -gx QUOTE 'it\\'s a \\\\ here'\nset -gx CACHE \"$HOME\"/'.cache/x y'\n"
        );
    }
}
