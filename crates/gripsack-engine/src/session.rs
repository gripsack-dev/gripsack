//! Spec: docs/spec/env.md
//!
//! The variables of an environment or a generation: resolved against its
//! tools, evaluated for a program that is started, and written for a shell
//! (`env.sh`, `env.fish`, `grip env`, the shell hook).

use gripsack_manifest::model::{EnvAtom, EnvExpr, ToolEntry, ValueAtom};
use serde::{Deserialize, Serialize};
use std::ffi::{OsStr, OsString};
use std::path::Path;

/// The variables of an environment for a POSIX shell.
pub const ENV_SH: &str = "env.sh";
/// The variables of an environment for fish.
pub const ENV_FISH: &str = "env.fish";
/// The variable whose first part is always the environment's commands.
pub(crate) const PATH: &str = "PATH";

/// One member of a resolved value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResolvedPart {
    /// A literal string.
    Literal(String),
    /// A path below `$HOME`, without the leading `~/`.
    UnderHome(String),
    /// The value the variable has outside; at most one of a value's parts.
    Caller,
}

/// A variable with every tool's path in it found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResolvedVar {
    /// The variable is taken away.
    Unset,
    /// The members, joined by `:`.
    Parts(Vec<ResolvedPart>),
}

/// `expr` with each tool's path found by `entry`. A member of a list may not
/// hold the separator: `colon` makes the error of the sentence that says so.
///
/// # Errors
///
/// What `entry` fails with, and `colon`.
pub(crate) fn resolve<E>(
    expr: &EnvExpr,
    mut entry: impl FnMut(&ToolEntry) -> Result<String, E>,
    colon: impl Fn(String) -> E,
) -> Result<ResolvedVar, E> {
    let mut part = |atom: &EnvAtom| {
        Ok(match atom {
            EnvAtom::Value(ValueAtom::Literal(text)) => ResolvedPart::Literal(text.clone()),
            EnvAtom::Value(ValueAtom::Home(rest)) => ResolvedPart::UnderHome(rest.clone()),
            EnvAtom::Value(ValueAtom::Tool(at)) => ResolvedPart::Literal(entry(at)?),
            EnvAtom::Destination(at) => match at.value.under_home() {
                Some(rest) => ResolvedPart::UnderHome(rest.to_owned()),
                None => ResolvedPart::Literal(at.value.as_str().to_owned()),
            },
            EnvAtom::Caller => ResolvedPart::Caller,
        })
    };
    let mut members = |atoms: &[EnvAtom]| {
        atoms
            .iter()
            .map(|atom| {
                let part = part(atom)?;
                match &part {
                    ResolvedPart::Literal(text) if text.contains(':') => {
                        Err(colon(format!("list member `{text}` contains `:`")))
                    }
                    ResolvedPart::UnderHome(rest) if rest.contains(':') => {
                        Err(colon(format!("list member `~/{rest}` contains `:`")))
                    }
                    ResolvedPart::Literal(_)
                    | ResolvedPart::UnderHome(_)
                    | ResolvedPart::Caller => Ok(part),
                }
            })
            .collect::<Result<Vec<_>, E>>()
    };
    Ok(match expr {
        EnvExpr::Unset => ResolvedVar::Unset,
        EnvExpr::List(atoms) => ResolvedVar::Parts(members(atoms)?),
        EnvExpr::Extend { prepend, append } => {
            let mut parts = members(prepend)?;
            parts.push(ResolvedPart::Caller);
            parts.extend(members(append)?);
            ResolvedVar::Parts(parts)
        }
        EnvExpr::Value(atom) => ResolvedVar::Parts(vec![part(atom)?]),
    })
}

/// `rest` below `home`, as a variable has it; `~/REST` without a home.
#[tauten::pure]
pub(crate) fn under(home: Option<&Path>, rest: &str) -> OsString {
    match home {
        Some(home) => home.join(rest).into(),
        None => format!("~/{rest}").into(),
    }
}

impl ResolvedVar {
    /// Whether the value outside is a part of it, or it takes that away: such
    /// a variable has no value of its own to record.
    pub(crate) fn depends_on_the_caller(&self) -> bool {
        match self {
            ResolvedVar::Unset => true,
            ResolvedVar::Parts(parts) => parts.contains(&ResolvedPart::Caller),
        }
    }

    /// The value for a program started where the variable is `callers`;
    /// `None` is no variable. An empty value outside is no part of a list.
    #[tauten::pure]
    pub(crate) fn evaluate(
        &self,
        home: Option<&Path>,
        callers: Option<&OsStr>,
    ) -> Option<OsString> {
        let ResolvedVar::Parts(parts) = self else {
            return None;
        };
        let callers = callers.filter(|value| !value.is_empty());
        let mut joined: Option<OsString> = None;
        for part in parts {
            let text = match part {
                ResolvedPart::Literal(text) => text.into(),
                ResolvedPart::UnderHome(rest) => under(home, rest),
                ResolvedPart::Caller => match callers {
                    Some(value) => value.to_owned(),
                    None => continue,
                },
            };
            joined = Some(match joined {
                Some(mut before) => {
                    before.push(":");
                    before.push(text);
                    before
                }
                None => text,
            });
        }
        joined
    }
}

/// `vars` with `bin` first in `PATH`, which no variable of the file comes
/// before; and `PATH` last.
#[tauten::pure]
pub(crate) fn with_bin(vars: &[(String, ResolvedVar)], bin: &str) -> Vec<(String, ResolvedVar)> {
    let (path, mut all): (Vec<_>, Vec<_>) =
        vars.iter().cloned().partition(|(name, _)| name == PATH);
    let rest = match path.into_iter().next() {
        Some((_, ResolvedVar::Parts(parts))) => parts,
        Some((_, ResolvedVar::Unset)) | None => vec![ResolvedPart::Caller],
    };
    let mut parts = vec![ResolvedPart::Literal(bin.to_owned())];
    parts.extend(rest);
    all.push((PATH.to_owned(), ResolvedVar::Parts(parts)));
    all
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

/// How one shell sets a variable.
#[derive(Clone, Copy)]
pub(crate) struct Syntax {
    /// Text as one word.
    pub quoted: fn(&str) -> String,
    /// `NAME` set to a word, without a line end.
    pub set: fn(&str, &str) -> String,
    /// `NAME` taken away, without a line end.
    pub unset: fn(&str) -> String,
    /// Any text, in a pattern.
    any: &'static str,
    /// By the value `NAME` has: the first word when it is empty, nothing when
    /// it matches one of the patterns, the last word otherwise.
    choose: fn(&Self, &str, &Choice) -> String,
}

/// The words of a value that has the caller's in it.
struct Choice {
    /// Without the caller's value.
    alone: String,
    /// What a value looks like that has the other members already.
    pattern: String,
    /// Around the caller's value.
    around: String,
}

/// `env.sh`, and `grip env --shell sh`.
pub(crate) const SH: Syntax = Syntax {
    quoted: sh_quoted,
    set: |name, word| format!("export {name}={word}"),
    unset: |name| format!("unset {name}"),
    any: "*",
    choose: sh_choice,
};

/// `env.fish`, and `grip env --shell fish`.
pub(crate) const FISH: Syntax = Syntax {
    quoted: fish_quoted,
    set: |name, word| format!("set -gx {name} {word}"),
    unset: |name| format!("set -e {name}"),
    any: "'*'",
    choose: fish_choice,
};

/// What the bash and zsh hooks run: the value before is kept, to be restored.
pub(crate) const SAVING_SH: Syntax = Syntax {
    set: |name, word| format!("_gripsack_set {name} {word}"),
    unset: |name| format!("_gripsack_save {name}; unset {name}"),
    ..SH
};

/// What the fish hook runs.
pub(crate) const SAVING_FISH: Syntax = Syntax {
    set: |name, word| format!("_gripsack_set {name} {word}"),
    unset: |name| format!("_gripsack_save {name}; set -e {name}"),
    ..FISH
};

fn sh_choice(syntax: &Syntax, name: &str, choice: &Choice) -> String {
    let Choice {
        alone,
        pattern,
        around,
    } = choice;
    let set = syntax.set;
    format!(
        "case \"${{{name}-}}\" in\n'') {} ;;\n{alone}|{pattern}) ;;\n*) {} ;;\nesac\n",
        set(name, alone),
        set(name, around)
    )
}

fn fish_choice(syntax: &Syntax, name: &str, choice: &Choice) -> String {
    let Choice {
        alone,
        pattern,
        around,
    } = choice;
    let set = syntax.set;
    format!(
        "switch \"${name}\"\ncase ''\n    {}\ncase {alone} {pattern}\ncase '*'\n    {}\nend\n",
        set(name, alone),
        set(name, around)
    )
}

/// The lines that give `name` its value, or none. Running them again changes
/// nothing: members the caller's value already has at its ends are not added
/// twice.
pub(crate) fn statement(syntax: &Syntax, name: &str, value: &ResolvedVar) -> String {
    let ResolvedVar::Parts(parts) = value else {
        return format!("{}\n", (syntax.unset)(name));
    };
    let word = |callers: Option<&str>| {
        let members: Vec<String> = parts
            .iter()
            .filter_map(|part| match part {
                ResolvedPart::Literal(text) => Some((syntax.quoted)(text)),
                ResolvedPart::UnderHome(rest) => {
                    Some(format!("\"$HOME\"/{}", (syntax.quoted)(rest)))
                }
                ResolvedPart::Caller => callers.map(str::to_owned),
            })
            .collect();
        members.join(":")
    };
    if !parts.contains(&ResolvedPart::Caller) {
        return format!("{}\n", (syntax.set)(name, &word(None)));
    }
    if parts.len() == 1 {
        return String::new();
    }
    let choice = Choice {
        alone: word(None),
        pattern: word(Some(syntax.any)),
        around: word(Some(&format!("\"${name}\""))),
    };
    (syntax.choose)(syntax, name, &choice)
}

/// `env.sh` and `env.fish` with `vars`: the session files of an
/// environment and of a generation.
#[tauten::pure]
pub(crate) fn session(vars: &[(String, ResolvedVar)]) -> [(&'static str, String); 2] {
    let script = |syntax: &Syntax| {
        vars.iter()
            .map(|(name, value)| statement(syntax, name, value))
            .collect()
    };
    [(ENV_SH, script(&SH)), (ENV_FISH, script(&FISH))]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn literal(text: &str) -> ResolvedPart {
        ResolvedPart::Literal(text.to_owned())
    }

    #[test]
    fn a_value_is_one_word_in_both_shells() {
        let one = |name: &str, part| (name.to_owned(), ResolvedVar::Parts(vec![part]));
        let vars = [
            one("PLAIN", literal("a b")),
            one("QUOTE", literal(r"it's a \ here")),
            one("CACHE", ResolvedPart::UnderHome(".cache/x y".into())),
            ("GONE".to_owned(), ResolvedVar::Unset),
        ];
        let [(_, sh), (_, fish)] = session(&vars);
        assert_eq!(
            sh,
            "export PLAIN='a b'\nexport QUOTE='it'\\''s a \\ here'\nexport CACHE=\"$HOME\"/'.cache/x y'\nunset GONE\n"
        );
        assert_eq!(
            fish,
            "set -gx PLAIN 'a b'\nset -gx QUOTE 'it\\'s a \\\\ here'\nset -gx CACHE \"$HOME\"/'.cache/x y'\nset -e GONE\n"
        );
    }

    #[test]
    fn the_callers_value_is_a_member_when_there_is_one() {
        let man = ResolvedVar::Parts(vec![
            literal("/a"),
            ResolvedPart::Caller,
            ResolvedPart::UnderHome("z".into()),
        ]);
        let home = Some(Path::new("/h"));
        let value = |callers: Option<&str>| man.evaluate(home, callers.map(OsStr::new));
        assert_eq!(value(Some("/usr:")), Some("/a:/usr::/h/z".into()));
        assert_eq!(value(Some("")), Some("/a:/h/z".into()));
        assert_eq!(value(None), Some("/a:/h/z".into()));
        let only = ResolvedVar::Parts(vec![ResolvedPart::Caller]);
        assert_eq!(only.evaluate(home, None), None);
        assert_eq!(statement(&SH, "MANPATH", &only), "");
    }

    #[test]
    fn nothing_comes_before_the_commands() {
        let own = ResolvedVar::Parts(vec![literal("/mine"), ResolvedPart::Caller]);
        let vars = [(PATH.to_owned(), own), ("Z".to_owned(), ResolvedVar::Unset)];
        let all = with_bin(&vars, "/bin-of-env");
        assert_eq!(
            all.last(),
            Some(&(
                PATH.to_owned(),
                ResolvedVar::Parts(vec![
                    literal("/bin-of-env"),
                    literal("/mine"),
                    ResolvedPart::Caller
                ])
            ))
        );
        assert_eq!(all.len(), 2);
    }
}
