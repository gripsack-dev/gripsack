//! `grip store-verify` — retained payload audit and explicit repair.

use crate::render::Palette;
use gripsack_exec::report::Tone;
use gripsack_exec::verify_store::VerifyPhase;
use std::process::ExitCode;

pub fn store_verify(repair: bool, palette: Palette) -> ExitCode {
    let home = gripsack_host::store::gripsack_home();
    // repair deletes store paths — the session IS the lifecycle-lock
    // contract (0045 F4), so an in-flight apply's just-published path
    // can't vanish between its manifest write and the flip.
    let session = match gripsack_exec::LifecycleSession::acquire(&home) {
        Ok(session) => session,
        Err(e) => {
            eprintln!("grip: cannot take the apply lock: {e}");
            return ExitCode::FAILURE;
        }
    };
    // Phases go to stderr so piped stdout stays the findings and the summary.
    let mut announce = |phase| match phase {
        VerifyPhase::Generations { generations } => {
            eprintln!(
                "verifying {generations} {}…",
                plural(generations, "generation")
            );
        }
        VerifyPhase::NativeRoots { roots } => {
            eprintln!("verifying {roots} native store {}…", plural(roots, "root"));
        }
    };
    match gripsack_exec::verify_store::verify_store_reporting(&session, repair, &mut announce) {
        Ok(verification) if verification.reports.is_empty() => {
            println!(
                "{}",
                palette.good(&format!(
                    "store: ok ({} {} verified)",
                    verification.verified,
                    plural(verification.verified, "entry")
                ))
            );
            ExitCode::SUCCESS
        }
        Ok(verification) => {
            for (output, _kind, summary) in &verification.reports {
                println!("  {} {}", palette.warn(output), summary);
            }
            let repaired = verification
                .reports
                .iter()
                .filter(|(_, tone, _)| *tone == Tone::Done)
                .count();
            let problems = verification.reports.len() - repaired;
            let mut summary = format!(
                "store: {} {} verified, {problems} {}",
                verification.verified,
                plural(verification.verified, "entry"),
                plural(problems, "problem")
            );
            if repaired > 0 {
                summary.push_str(&format!(", {repaired} repaired"));
            }
            println!("{}", palette.warn(&summary));
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("grip: store verify failed: {e}");
            ExitCode::FAILURE
        }
    }
}

fn plural(count: usize, noun: &str) -> String {
    match (count, noun) {
        (1, _) => noun.to_owned(),
        (_, "entry") => "entries".to_owned(),
        _ => format!("{noun}s"),
    }
}
