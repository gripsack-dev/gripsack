//! Spec: docs/spec/manifest.md
//!
//! A hook's interpreter, from the first line of its script.

use super::plan::Interpreter;
use crate::diag::{Code, DeclarationCode, Diagnostic, Span};
use crate::names::{HookName, RelPath};
use crate::resolve;

/// `E0125`, for a line that names no interpreter.
fn no_interpreter(hook: &HookName, span: Span, why: &str) -> Diagnostic {
    Diagnostic::new(
        Code::Declaration(DeclarationCode::HookInterpreter),
        format!("the first line of the hook `{hook}` names no interpreter: {why}"),
    )
    .at(span)
    .help("write `#!/usr/bin/env NAME` for a command or a tool of the environment, or an absolute path such as `#!/bin/sh` for a program of the machine")
}

/// The longest first line that is read: what Linux reads of one.
const LINE: usize = 255;

/// What the first line of a script says, before the environment is asked.
enum Shebang<'l> {
    /// No `#!`: `/bin/sh`.
    Shell,
    /// `env NAME`.
    Env(&'l str),
    /// An absolute path and the rest of the line.
    Path(&'l str, Option<&'l str>),
}

/// The table of docs/spec/deploy.md, "Hooks", without the environment.
#[tauten::pure]
fn shebang(line: &[u8]) -> Result<Shebang<'_>, &'static str> {
    let Some(rest) = line.strip_prefix(b"#!") else {
        return Ok(Shebang::Shell);
    };
    if line.len() > LINE {
        return Err("it is longer than 255 bytes");
    }
    let Ok(rest) = std::str::from_utf8(rest) else {
        return Err("it is not UTF-8");
    };
    if rest.chars().any(char::is_control) {
        return Err("it has a control character");
    }
    let blank = ' ';
    let rest = rest.trim_matches(blank);
    let (program, argument) = match rest.split_once(blank) {
        Some((program, argument)) => (program, Some(argument.trim_start_matches(blank))),
        None => (rest, None),
    };
    if !program.starts_with('/') {
        return Err("it is not an absolute path");
    }
    if program != "/usr/bin/env" && program != "/bin/env" {
        return Ok(Shebang::Path(program, argument));
    }
    match argument {
        None => Err("`env` is given no name"),
        Some(name) if name.starts_with('-') => Err("`env` is given an option"),
        Some(name) if name.contains(blank) => Err("`env` is given more than one word"),
        Some(name) => Ok(Shebang::Env(name)),
    }
}

/// The program `env NAME` names in the environment: its command `NAME`,
/// else `bin/NAME` of the tool called `NAME`.
fn of_environment(env: &resolve::ResolvedEnv, name: &str) -> Option<Interpreter> {
    let command = env
        .commands
        .iter()
        .find(|(command, _)| command.as_str() == name);
    if let Some((_, program)) = command {
        return Some(Interpreter::Environment {
            tool: program.tool.clone(),
            path: program.path.clone(),
        });
    }
    let launcher = env
        .launchers
        .iter()
        .find(|(command, _)| command.as_str() == name);
    if let Some((cmd, resolved)) = launcher {
        return Some(Interpreter::Launcher {
            command: cmd.clone(),
            owner: resolved.owner.clone(),
            launcher: resolved.clone(),
        });
    }
    let tool = env.tools.iter().find(|tool| tool.name.as_str() == name)?;
    Some(Interpreter::Environment {
        tool: tool.name.clone(),
        path: RelPath::new(&format!("bin/{name}")).ok()?,
    })
}

/// A hook's interpreter, from the first line of its script and the
/// environment.
#[tauten::pure]
pub(super) fn interpreter(
    env: &resolve::ResolvedEnv,
    hook: &HookName,
    span: Span,
    line: &[u8],
) -> Result<Interpreter, Diagnostic> {
    match shebang(line).map_err(|why| no_interpreter(hook, span, why))? {
        Shebang::Shell => Ok(Interpreter::Machine {
            program: String::from("/bin/sh"),
            argument: None,
        }),
        Shebang::Path(program, argument) => Ok(Interpreter::Machine {
            program: program.to_owned(),
            argument: argument.map(str::to_owned),
        }),
        Shebang::Env(name) => of_environment(env, name).ok_or_else(|| {
            Diagnostic::new(
                Code::Declaration(DeclarationCode::HookInterpreter),
                format!(
                    "the hook `{hook}` asks for `env {name}`, and the environment `{}` has no command and no tool `{name}`",
                    env.label()
                ),
            )
            .at(span)
            .note("`env NAME` is the environment's own; the machine's `PATH` is not searched")
            .help(format!(
                "write `#!/bin/{name}` for the machine's own, or add a tool that provides `{name}`"
            ))
        }),
    }
}
