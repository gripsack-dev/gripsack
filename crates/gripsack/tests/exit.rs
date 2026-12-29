//! Spec: docs/spec/cli.md
//!
//! The exit status (`CLI-4`): 0 success, 1 only when a `--check` found a
//! difference, 2 for every `Report` and for a command line clap refuses;
//! `run` returns the command's own. First the mapping itself, over every
//! code; then the real binary, one command for each status.

use gripsack_cli::exit::{self, Outcome};
use gripsack_manifest::diag::{Code, Diagnostic, Report};
use std::path::Path;
use std::process::Command;

/// `grip ARGS` in `directory`, with a home and a state directory of its own.
fn grip(directory: &Path, home: &Path, args: &[&str]) -> i32 {
    let output = Command::new(env!("CARGO_BIN_EXE_grip"))
        .args(args)
        .current_dir(directory)
        .env_clear()
        .env("HOME", home)
        .env("GRIPSACK_HOME", home.join("state"))
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    output
        .status
        .code()
        .unwrap_or_else(|| panic!("grip {args:?} was killed"))
}

// claim: CLI-4
#[test]
fn mapping() {
    assert_eq!(exit::status(&Ok(Outcome::Done)), 0);
    assert_eq!(exit::status(&Ok(Outcome::Difference)), 1);
    assert_eq!(exit::status(&Ok(Outcome::HooksFailed)), 3);
    for code in Code::ALL {
        // Also a report of one warning: a command that returns a `Report`
        // has failed, and a warning that fails nothing is not returned.
        let report = Report::one(Diagnostic::new(*code, "refused"));
        assert_eq!(exit::status(&Err(report)), 2, "{code}");
    }

    let sandbox = tempfile::tempdir().unwrap();
    let home = sandbox.path().join("home");
    let project = sandbox.path().join("project");
    let broken = sandbox.path().join("broken");
    let empty = sandbox.path().join("empty");
    for directory in [&home, &project, &broken, &empty] {
        std::fs::create_dir(directory).unwrap();
    }
    std::fs::write(project.join("gripsack.toml"), "[tools]\n").unwrap();
    std::fs::write(broken.join("gripsack.toml"), "[tools]\nrg = \"npm:rg\"\n").unwrap();
    let status = |directory: &Path, args: &[&str]| grip(directory, &home, args);

    // 0: the command did what it was asked, or had nothing to do.
    assert_eq!(status(&project, &["check"]), 0);
    assert_eq!(status(&project, &["check", "--json"]), 0);
    assert_eq!(status(&project, &["lock"]), 0);
    assert_eq!(status(&project, &["lock", "--check"]), 0);
    assert_eq!(status(&project, &["update", "--check"]), 0);
    assert_eq!(status(&project, &["sync"]), 0);
    assert_eq!(status(&empty, &["--help"]), 0);
    assert_eq!(status(&empty, &["--version"]), 0);
    assert_eq!(status(&empty, &["init"]), 0);
    assert_eq!(status(&project, &["gc", "--dry-run"]), 0);
    assert_eq!(status(&project, &["gc"]), 0);
    // What the state directory holds, shown, whatever it is.
    assert_eq!(status(&project, &["generations"]), 0);
    assert_eq!(status(&project, &["status"]), 0);
    assert_eq!(status(&project, &["doctor", "--store"]), 0);

    // 1: a `--check` found a difference, and nothing else is 1.
    let stale = sandbox.path().join("stale");
    std::fs::create_dir(&stale).unwrap();
    std::fs::write(
        stale.join("gripsack.toml"),
        "[tools]\nrg = \"github:BurntSushi/ripgrep\"\n",
    )
    .unwrap();
    assert_eq!(status(&stale, &["lock", "--check"]), 1);
    assert!(
        !stale.join("gripsack.lock").exists(),
        "`--check` writes nothing"
    );

    // 2: every report, with or without `--check` and `--json`.
    assert_eq!(status(&broken, &["check"]), 2);
    assert_eq!(status(&broken, &["check", "--json"]), 2);
    assert_eq!(status(&broken, &["lock", "--check"]), 2);
    assert_eq!(status(&broken, &["update", "--check"]), 2);
    assert_eq!(status(&stale, &["--locked", "lock"]), 2);
    assert_eq!(status(&stale, &["--locked", "lock", "--check"]), 2);
    assert_eq!(status(&stale, &["--locked", "check"]), 2);
    assert_eq!(status(&project, &["update", "absent"]), 2);
    assert_eq!(status(&project, &["sync", "-e", "absent"]), 2);
    assert_eq!(status(&project, &["init"]), 2);
    assert_eq!(status(sandbox.path(), &["check"]), 2);
    // No home workspace to deploy.
    for deploying in ["plan", "apply", "rollback"] {
        assert_eq!(status(&project, &[deploying]), 2, "{deploying}");
    }
    assert_eq!(status(&project, &["plan", "--check"]), 2);
    assert_eq!(status(&project, &["add", "not-a-spec"]), 2);
    assert_eq!(status(&project, &["adopt", "x"]), 2);
    // 2: what clap refuses.
    assert_eq!(status(&project, &["why-owns", "x"]), 2);
    assert_eq!(status(&project, &["check", "--no-such-option"]), 2);
    assert_eq!(status(&project, &["run"]), 2);

    // `run`: the command's own status, also 1.
    assert_eq!(status(&project, &["run", "--", "sh", "-c", "exit 0"]), 0);
    assert_eq!(status(&project, &["run", "--", "sh", "-c", "exit 1"]), 1);
    assert_eq!(status(&project, &["run", "--", "sh", "-c", "exit 7"]), 7);
    assert_eq!(
        status(&project, &["run", "--", "no-such-command-anywhere"]),
        2
    );
}
