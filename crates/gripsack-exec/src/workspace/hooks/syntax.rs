//! Pre-flip syntax check of `run_bash` bodies. The prepared argv is replayed
//! with `-n -O extglob` before `-c`, so bash parses the body and executes
//! nothing. The launch is a short supervised verification: it holds a durable
//! process lease, honours the apply deadline and captures stderr. Plan and
//! readonly preparation never reach this module.
use super::*;
use crate::workspace::profile_checks::Protection;
use gripsack_host::process::{Control, ProcessDisposition, ProcessLeases};
use gripsack_ir::{Diagnostic, codes, workspace_model::WorkspaceCommand};

/// Bash's `-n` parse of `body`, with `-O extglob` so that `!(a)` written after
/// `shopt -s extglob` is not rejected by a parse that never ran the `shopt`.
const SYNTAX_FLAGS: [&str; 3] = ["-n", "-O", "extglob"];

#[allow(clippy::too_many_arguments)]
pub(in crate::workspace) fn check(
    original: &WorkspaceCommand,
    bound: &WorkspaceCommand,
    span: &Span,
    realization: &Realization,
    host: &consumer::admit::NativeContext<'_>,
    options: &super::super::BuildOptions<'_>,
    protection: &Protection<'_>,
) -> Result<(), ExecError> {
    let WorkspaceCommand::RunBash { line_map, .. } = original else {
        return Ok(());
    };
    let base =
        gripsack_host::process::EnvironmentOverlay::admit(Vec::new(), Vec::new(), Vec::new())?;
    let prepared = consumer::command::prepare(
        bound,
        None,
        &consumer::admit::EnvironmentPlan::empty(),
        realization,
        host,
        &std::env::temp_dir(),
        options,
        &base,
    )?;
    let mut argv = prepared.argv;
    // The lowering ends `... -c <body> gripsack-bash`.
    let at = argv
        .len()
        .checked_sub(3)
        .filter(|at| argv[*at] == "-c")
        .ok_or_else(|| failure(span, "bash command has an unexpected argument layout"))?;
    argv.splice(at..at, SYNTAX_FLAGS.iter().map(OsString::from));
    let lease =
        super::super::roots::ProcessLease::register(protection.session, protection.closure)?;
    let handle = lease.duplicate_handle()?;
    let invocation = Invocation::admit(
        options.environment,
        ProcessRole::Verify,
        &prepared.program,
        &prepared.cwd,
        Limits {
            operation_deadline: Some(options.deadline),
            ..Limits::default()
        },
    )
    .and_then(|invocation| {
        invocation
            .with_overlay(prepared.overlay)
            .retain_leases(ProcessLeases {
                worker: None,
                retention: Some(handle),
            })
    });
    let invocation = match invocation {
        Ok(invocation) => invocation,
        Err(error) => {
            lease.release_unlaunched(protection.session)?;
            return Err(error.into());
        }
    };
    let argv: Vec<_> = argv.iter().map(OsString::as_os_str).collect();
    // A launch error leaves the root for lease-aware recovery, as for checks.
    let outcome = invocation
        .run_verification(&argv, |_| Control::Continue)
        .map_err(|error| failure(span, format!("bash syntax check could not run: {error}")))?;
    if outcome.receipt.disposition == ProcessDisposition::CleanupFailure {
        return Err(failure(
            span,
            format!(
                "bash syntax check cleanup is unconfirmed; process {} retained for recovery",
                lease.id().as_str()
            ),
        ));
    }
    lease.release(protection.session, &outcome.receipt)?;
    if outcome.success {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&outcome.stderr);
    if outcome.receipt.disposition != ProcessDisposition::Exited {
        return Err(failure(
            span,
            format!(
                "bash syntax check did not complete ({:?}): {}",
                outcome.receipt.disposition,
                stderr.trim()
            ),
        ));
    }
    Err(match parse_stderr(&stderr) {
        Some((line, message)) => {
            let at = remap(line_map, line, span);
            failure(&at, format!("bash syntax error: {message}"))
        }
        None => failure(span, format!("bash syntax check failed: {}", stderr.trim())),
    })
}

fn failure(span: &Span, message: impl Into<String>) -> ExecError {
    ExecError::Gate(
        Diagnostic::error(codes::EXEC_STEP, message)
            .with_label(Some(span.clone()), "bash body rejected here")
            .with_help("the body is checked with `bash -n` before the generation is linked"),
    )
}

/// The first `gripsack-bash: [-c: ]line N: text` diagnostic of `stderr`, with
/// bash's prefix removed. Bash's continuation lines (the quoted source line)
/// are appended so the message stays self-contained.
fn parse_stderr(stderr: &str) -> Option<(usize, String)> {
    let mut line = None;
    let mut messages: Vec<&str> = Vec::new();
    for text in stderr.lines() {
        let Some(rest) = text.strip_prefix("gripsack-bash: ") else {
            continue;
        };
        let rest = rest.strip_prefix("-c: ").unwrap_or(rest);
        let Some(rest) = rest.strip_prefix("line ") else {
            continue;
        };
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let Some(tail) = rest[digits..].strip_prefix(": ") else {
            continue;
        };
        let Ok(number) = rest[..digits].parse::<usize>() else {
            continue;
        };
        if line.is_none() {
            line = Some(number);
        }
        if line == Some(number) {
            messages.push(tail);
        }
    }
    Some((line?, messages.join("\n")))
}

/// Map a 1-based body line through the dedent `line_map` to the authored
/// `gripsack.ts` line; the command span stands when there is no usable entry.
fn remap(line_map: &[u32], line: usize, command: &Span) -> Span {
    match line
        .checked_sub(1)
        .and_then(|index| line_map.get(index))
        .copied()
        .filter(|source| *source >= 1)
    {
        Some(source) => Span {
            file: command.file.clone(),
            line: source,
            col: None,
        },
        None => command.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span() -> Span {
        Span {
            file: "gripsack.ts".into(),
            line: 10,
            col: Some(3),
        }
    }

    #[test]
    fn parses_bash_five_two_diagnostic() {
        let stderr = "gripsack-bash: -c: line 2: syntax error near unexpected token `then'\n\
                      gripsack-bash: -c: line 2: `if then'\n";
        let (line, message) = parse_stderr(stderr).unwrap();
        assert_eq!(line, 2);
        assert_eq!(
            message,
            "syntax error near unexpected token `then'\n`if then'"
        );
    }

    #[test]
    fn parses_without_the_dash_c_marker() {
        let (line, message) = parse_stderr("gripsack-bash: line 14: unexpected EOF\n").unwrap();
        assert_eq!((line, message.as_str()), (14, "unexpected EOF"));
    }

    #[test]
    fn ignores_unrelated_stderr() {
        assert!(parse_stderr("").is_none());
        assert!(parse_stderr("bash: something else\n").is_none());
        assert!(parse_stderr("gripsack-bash: -c: line x: nope\n").is_none());
        assert!(parse_stderr("gripsack-bash: -c: line 3 nope\n").is_none());
    }

    #[test]
    fn remaps_through_the_line_map() {
        let map = [12, 13, 15];
        assert_eq!(remap(&map, 1, &span()).line, 12);
        assert_eq!(remap(&map, 3, &span()).line, 15);
        assert_eq!(remap(&map, 3, &span()).file, "gripsack.ts");
    }

    #[test]
    fn falls_back_to_the_command_span() {
        let map = [12, 13];
        assert_eq!(remap(&map, 3, &span()), span());
        assert_eq!(remap(&map, 0, &span()), span());
        assert_eq!(remap(&[], 1, &span()), span());
        assert_eq!(remap(&[0], 1, &span()), span());
    }
}
