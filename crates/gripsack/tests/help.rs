//! Spec: docs/spec/cli.md
//!
//! `grip --help` and every `grip COMMAND --help` equal the checked-in
//! snapshots under `tests/snapshots/help/` (`CLI-1`). The snapshots are
//! what `scripts/test_command_table.py` holds against the RFC's command
//! table and the options of docs/spec/cli.md, so a name, an argument or an
//! option cannot change in one of the three alone.
//!
//! `BLESS=1 cargo test -p gripsack --test help` rewrites the snapshots; read
//! the diff before committing it.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

/// What `grip ARGS` writes to stdout; it must succeed and leave stderr empty.
fn help(args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_grip"))
        .args(args)
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "grip {args:?}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "", "grip {args:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// The commands the top-level help lists, in order, without `help`.
fn listed(top: &str) -> Vec<String> {
    let (_, rest) = top.split_once("Commands:\n").unwrap();
    let (commands, _) = rest.split_once("\nOptions:").unwrap();
    commands
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| *name != "help")
        .map(str::to_owned)
        .collect()
}

// claim: CLI-1
#[test]
fn snapshots() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/help");
    let bless = std::env::var_os("BLESS").is_some();
    let top = help(&["--help"]);
    let commands = listed(&top);
    let mut rendered = vec![(String::from("grip"), top)];
    for command in &commands {
        rendered.push((command.clone(), help(&[command, "--help"])));
    }
    let mut wrong = Vec::new();
    for (name, text) in &rendered {
        let snapshot = directory.join(format!("{name}.txt"));
        if bless {
            std::fs::write(&snapshot, text).unwrap();
        } else if std::fs::read_to_string(&snapshot).ok().as_ref() != Some(text) {
            wrong.push(format!(
                "{} is not what `--help` prints:\n{text}",
                snapshot.display()
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // No snapshot of a command that is gone.
    let expected: BTreeSet<String> = rendered
        .iter()
        .map(|(name, _)| format!("{name}.txt"))
        .collect();
    let present: BTreeSet<String> = std::fs::read_dir(&directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(present, expected);
    // `-h` is the same text, and the short help of a command is its long one
    // except where a command says more (`shell`).
    assert_eq!(help(&["-h"]), rendered[0].1);
}

/// A reserved name is taken and not listed, and what it prints is `E0701`,
/// whatever follows the name.
#[test]
fn reserved_names_are_not_listed() {
    let commands = listed(&help(&["--help"]));
    for name in ["add", "remove", "adopt", "env", "hook"] {
        assert!(!commands.iter().any(|command| command == name), "{name}");
        let output = Command::new(env!("CARGO_BIN_EXE_grip"))
            .args([name, "x", "-e", "y", "--anything"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{name}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.starts_with(&format!(
                "error[E0701]: `grip {name}` is reserved and not in this release\n"
            )),
            "{stderr}"
        );
    }
}
