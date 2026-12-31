//! Spec: docs/spec/deploy.md
//!
//! What a convergence, a refused take-over and the hooks say: the diagnostics
//! and the lines of `apply` and `rollback`.

use super::failure::{engine, unreadable};
use crate::exit::Outcome;
use crate::output::{Output, observing};
use gripsack_engine::deploy::hooks::{self, Ran};
use gripsack_engine::deploy::{
    ConvergeReport, DeployCaps, Drifted, Left, RestoredKind, Settled, Warning,
};
use gripsack_engine::port::{Clock, Fs, Spawn};
use gripsack_manifest::diag::{Code, DeployCode, Diagnostic, Report};

/// `W0510`, `W0511`, `W0512` and the drift a convergence left.
fn reported(report: &ConvergeReport) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for warning in &report.warnings {
        out.push(match warning {
            Warning::Displaced { destination, copy } => Diagnostic::new(
                Code::Deploy(DeployCode::KeptUnexpected),
                format!(
                    "`{destination}` held something gripsack did not expect; it is kept at `{}`",
                    copy.display()
                ),
            )
            .help("copy it back from there if you want it; `grip status` lists what is kept"),
            Warning::Unrestored { destination, copy } => Diagnostic::new(
                Code::Deploy(DeployCode::KeptDisplaced),
                format!(
                    "what `{destination}` held before gripsack could not be put back; it is kept at `{}`",
                    copy.display()
                ),
            )
            .help("copy it back from there if you want it; `grip status` lists what is kept"),
            Warning::NoExchange { destination } => Diagnostic::new(
                Code::Deploy(DeployCode::NoAtomicExchange),
                format!(
                    "`{destination}` is on a filesystem without atomic exchange: it was checked, then replaced"
                ),
            )
            .help("an edit made between the two steps is kept and reported"),
            // Said by [`notes`]: it is how the filesystem is, or what the user
            // asked for, not a warning.
            Warning::NoBits { .. } | Warning::Visible { .. } | Warning::TakenOver { .. } => {
                continue;
            }
        });
    }
    for left in &report.left {
        let (destination, why) = match left {
            Left::Drift(destination) => (destination, "was changed outside gripsack"),
            Left::Raced(destination) => (destination, "changed while it was written"),
        };
        out.push(
            Diagnostic::new(
                Code::Deploy(DeployCode::ForeignObject),
                format!("`{destination}` {why} and was left as it is"),
            )
            .help(format!(
                "`grip apply --take-over {destination}` replaces it, keeping your version"
            )),
        );
    }
    out
}

/// What a convergence found about the filesystems it wrote to.
fn notes(report: &ConvergeReport, out: &mut Output<'_>) {
    for warning in &report.warnings {
        if let Warning::NoBits { directory } = warning {
            out.say(&format!(
                "note: `{}` is on a filesystem that keeps no permission bits: its files are compared by their bytes\n",
                directory.display()
            ));
        } else if let Warning::TakenOver { destination, copy } = warning {
            out.say(&format!(
                "Took over {destination}; your version is kept at {}\n",
                copy.display()
            ));
        } else if let Warning::Visible { path, archive } = warning {
            out.say(&format!(
                "Visible backup path: {} (private archive: {}; the archived and captured occupants may differ). Inspect by hand.\n",
                path.display(), archive.display()
            ));
        }
    }
}

/// One line for each destination where converge put back what had been
/// displaced (#817).
fn restored(report: &ConvergeReport, out: &mut Output<'_>) {
    for item in &report.restored {
        let verb = out.palette().good("Put back");
        match &item.kind {
            RestoredKind::File => out.say(&format!("{verb} {} (file)\n", item.destination)),
            RestoredKind::Link(target) => out.say(&format!(
                "{verb} {} (link to {})\n",
                item.destination,
                target.display()
            )),
        }
    }
}

/// Everything a convergence has to say.
pub(in crate::commands) fn said(report: &ConvergeReport, out: &mut Output<'_>) {
    if !out.json() {
        restored(report, out);
        notes(report, out);
    }
    out.diagnostics(&reported(report));
}

/// What a recovery and the convergence after it put back and left, together.
pub(super) fn together(mut recovered: ConvergeReport, report: ConvergeReport) -> ConvergeReport {
    recovered.restored.extend(report.restored);
    recovered.left.extend(report.left);
    recovered
}

/// `E0501` for each destination an apply would replace without consent.
pub(super) fn refused(drifted: &[Drifted]) -> Report {
    let diagnostics = drifted
        .iter()
        .map(|drifted| {
            let message = if drifted.bits_only {
                format!(
                    "`{}` holds what gripsack would put there with other permission bits: only the executable or the private bit differs",
                    drifted.destination
                )
            } else if drifted.keys.is_empty() {
                format!(
                    "`{}` holds something gripsack did not put there",
                    drifted.destination
                )
            } else {
                format!(
                    "`{}` holds values gripsack did not put there: `{}`",
                    drifted.destination,
                    drifted.keys.join("`, `")
                )
            };
            Diagnostic::new(Code::Deploy(DeployCode::ForeignObject), message)
            .help(format!(
                "`grip apply --take-over {}` replaces {}, keeping your version; nothing was changed",
                drifted.path.display(),
                if drifted.keys.is_empty() { "it" } else { "them" }
            ))
        })
        .collect();
    Report::in_order(diagnostics).unwrap_or_else(unreadable)
}

/// `E0505` for each hook that failed: the generation stands.
fn hooks_failed(ran: &Ran) -> Vec<Diagnostic> {
    ran.failed
        .iter()
        .map(|failed| {
            Diagnostic::new(
                Code::Deploy(DeployCode::HookFailed),
                format!("the hook `{}` failed: {}", failed.name, failed.why),
            )
            .help("the generation stands; the hook runs again at the next `grip apply`")
        })
        .collect()
}

/// The hooks that are due, then the outcome: `E0505` when one failed.
pub(super) fn finish<F: Fs, S: Spawn>(
    settled: &Settled,
    caps: &DeployCaps<'_, F, S>,
    clock: &dyn Clock,
    out: &mut Output<'_>,
) -> Result<(Ran, Outcome), Report> {
    let ran = engine(observing(out, clock, |progress, _| {
        hooks::run_due_observed(settled, caps, progress)
    }))?;
    if !out.json() {
        for name in &ran.succeeded {
            let done = out.palette().good("Ran");
            out.say(&format!("{done} hook {name}\n"));
        }
        for blocked in &ran.blocked {
            out.say(&format!(
                "Blocked hook {} (predecessor `{}` failed)\n",
                blocked.name, blocked.failed_predecessor
            ));
        }
    }
    if ran.failed.is_empty() {
        return Ok((ran, Outcome::Done));
    }
    out.diagnostics(&hooks_failed(&ran));
    Ok((ran, Outcome::HooksFailed))
}
