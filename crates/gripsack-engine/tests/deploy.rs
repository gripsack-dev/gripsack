//! Spec: docs/spec/deploy.md
//!
//! Stage, commit and converge on a `MemFs`: what each mode writes, what is
//! displaced and put back, what an equal manifest does, rollback, hooks, a
//! destination on another filesystem, and one that keeps no permission
//! bits.

mod support;

use gripsack_engine::deploy::{Applied, Left, Phase, Warning, hooks};
use gripsack_engine::port::{MemFs, MemSpawn, Mount, Status};
use std::path::PathBuf;
use support::deploy::*;

fn converged(applied: Applied) -> gripsack_engine::deploy::ConvergeReport {
    match applied {
        Applied::Converged { report, .. } => report,
        other => panic!("not converged: {other:?}"),
    }
}

#[test]
fn every_mode_installs_updates_and_removes() {
    let fs = world();
    write(&fs, &home(".profile"), b"export A=1\n", 0o644);
    let first = Plan::new()
        .link("~/.bashrc", b"alias ll='ls -l'\n")
        .copy("~/.config/app/app.toml", b"x = 1\n", false)
        .copy("~/bin/run", b"#!/bin/sh\n", true)
        .block("~/.profile", b"export B=2\n");
    let report = converged(apply(&fs, &first).unwrap());
    assert!(report.warnings.is_empty(), "{report:?}");
    assert_eq!(found(&fs, &home(".bashrc")), stable(".bashrc"));
    assert_eq!(resolve(&fs, ".bashrc").unwrap(), b"alias ll='ls -l'\n");
    assert_eq!(
        found(&fs, &home(".config/app/app.toml")),
        Found::File(b"x = 1\n".to_vec(), 0o644)
    );
    assert_eq!(
        found(&fs, &home("bin/run")),
        Found::File(b"#!/bin/sh\n".to_vec(), 0o755)
    );
    let Found::File(profile, 0o644) = found(&fs, &home(".profile")) else {
        panic!("no profile");
    };
    let profile = String::from_utf8(profile).unwrap();
    assert!(profile.starts_with("export A=1\n"), "{profile}");
    assert!(profile.contains("export B=2\n"), "{profile}");
    assert_eq!(phase(&fs), Phase::Settled { current: Some(1) });
    assert!(temporaries(&fs).is_empty());

    // The next generation: the link's content moves at the switch, the copy
    // is rewritten, the block replaced, the command removed.
    let second = Plan::new()
        .link("~/.bashrc", b"alias la='ls -a'\n")
        .copy("~/.config/app/app.toml", b"x = 2\n", false)
        .block("~/.profile", b"export B=3\n");
    converged(apply(&fs, &second).unwrap());
    assert_eq!(found(&fs, &home(".bashrc")), stable(".bashrc"));
    assert_eq!(resolve(&fs, ".bashrc").unwrap(), b"alias la='ls -a'\n");
    assert_eq!(
        found(&fs, &home(".config/app/app.toml")),
        Found::File(b"x = 2\n".to_vec(), 0o644)
    );
    assert_eq!(found(&fs, &home("bin/run")), Found::Nothing);
    let Found::File(profile, _) = found(&fs, &home(".profile")) else {
        panic!("no profile");
    };
    let profile = String::from_utf8(profile).unwrap();
    assert!(profile.contains("export B=3\n") && !profile.contains("B=2"), "{profile}");
    assert_eq!(profile.matches(">>> gripsack").count(), 1, "{profile}");
    assert_eq!(phase(&fs), Phase::Settled { current: Some(2) });

    // Unmanaged: the block is cut out and every byte of the user's stays.
    converged(apply(&fs, &Plan::new()).unwrap());
    assert_eq!(
        found(&fs, &home(".profile")),
        Found::File(b"export A=1\n".to_vec(), 0o644)
    );
    assert_eq!(found(&fs, &home(".bashrc")), Found::Nothing);
    assert!(temporaries(&fs).is_empty());
    assert!(records(&fs).is_empty(), "{:?}", records(&fs));
}
