//! Spec: docs/spec/deploy.md
//!
//! `grip release`: a path is let go and keeps what it shows.

mod support;

use gripsack_engine::deploy::interpret::Kind;
use gripsack_engine::deploy::{Applied, ConvergeReport, DeployError, Phase, Unreleasable};
use gripsack_engine::port::{CrashKinds, MemFs, PendingBound, explore};
use gripsack_manifest::document::Format;
use support::deploy::*;

const ALL: [&str; 6] = [
    "~/.link", "~/.run", "~/.copy", "~/.seed", "~/.block", "~/.keys",
];

fn stays() -> Plan {
    Plan::new().link("~/.other", b"other\n")
}

/// [`stays`] and one path of each mode.
fn every_mode() -> Plan {
    stays()
        .link("~/.link", b"linked\n")
        .copy("~/.copy", b"copied\n", false)
        .copy("~/.run", b"#!/bin/sh\n", true)
        .seed("~/.seed", b"seeded\n")
        .block("~/.block", b"lines\n")
        .patch("~/.keys", Format::Json, &[(&["a"], "1")])
}

/// A home that had a file at three of the paths.
fn deployed() -> MemFs {
    let fs = world();
    write(&fs, &home(".link"), b"first\n", 0o600);
    write(&fs, &home(".block"), b"above\n", 0o600);
    write(&fs, &home(".keys"), b"{\"a\": 0, \"b\": 2}\n", 0o644);
    let applied = take_over(&fs, &every_mode()).unwrap();
    assert!(matches!(applied, Applied::Converged { .. }), "{applied:?}");
    fs
}

fn unchanged(fs: &MemFs, plan: &Plan) {
    let applied = apply(fs, plan).unwrap();
    assert!(matches!(applied, Applied::Unchanged { .. }), "{applied:?}");
}

fn released(fs: &MemFs, asked: &[&str]) -> ConvergeReport {
    let (report, going) = release(fs, asked).unwrap().unwrap();
    assert_eq!(going.len(), asked.len(), "{going:?}");
    assert!(report.left.is_empty(), "{report:?}");
    assert!(report.restored.is_empty(), "{report:?}");
    report
}

fn file(text: &str, mode: u32) -> Found {
    Found::File(text.as_bytes().to_vec(), mode)
}

/// What each path shows once it is let go.
fn let_go(fs: &MemFs) -> [(&'static str, Found, Found); 6] {
    [
        (".link", file("linked\n", 0o644)),
        (".run", file("#!/bin/sh\n", 0o755)),
        (".copy", file("copied\n", 0o644)),
        (".seed", file("seeded\n", 0o644)),
        (".block", file("above\nlines\n", 0o600)),
        (".keys", file("{\"a\": 1, \"b\": 2}\n", 0o644)),
    ]
    .map(|(path, expected)| (path, expected, found(fs, &home(path))))
}

// claim: DEP-73
// claim: DEP-74
#[test]
fn each_mode_keeps_what_it_shows() {
    let fs = deployed();
    released(&fs, &ALL);
    for (path, expected, there) in let_go(&fs) {
        assert_eq!(there, expected, "{path}");
    }
    assert_eq!(found(&fs, &home(".other")), stable(".other"));
    // What had stood there and does not return is kept and listed.
    let mut kept_for: Vec<_> = records(&fs)
        .into_iter()
        .map(|record| (record.destination, record.kind))
        .collect();
    kept_for.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        kept_for,
        [
            ("~/.keys".to_owned(), Kind::Unrestored),
            ("~/.link".to_owned(), Kind::Unrestored)
        ]
    );
    assert!(kept(&fs, b"first\n"));
    // Nothing of them is left to do or to undo.
    unchanged(&fs, &stays());
    apply(&fs, &Plan::new()).unwrap();
    for (path, expected, there) in let_go(&fs) {
        assert_eq!(there, expected, "{path}");
    }
    assert!(temporaries(&fs).is_empty());
}

// claim: DEP-73
#[test]
fn an_edit_stays_too() {
    let fs = deployed();
    remove(&fs, &home(".link"));
    write(&fs, &home(".link"), b"mine\n", 0o640);
    write(&fs, &home(".copy"), b"mine\n", 0o600);
    write(&fs, &home(".seed"), b"mine\n", 0o600);
    write(&fs, &home(".keys"), b"{\"a\": 5}\n", 0o644);
    remove(&fs, &home(".run"));
    released(&fs, &["~/.link", "~/.copy", "~/.seed", "~/.keys", "~/.run"]);
    assert_eq!(found(&fs, &home(".link")), file("mine\n", 0o640));
    assert_eq!(found(&fs, &home(".copy")), file("mine\n", 0o600));
    assert_eq!(found(&fs, &home(".seed")), file("mine\n", 0o600));
    assert_eq!(found(&fs, &home(".keys")), file("{\"a\": 5}\n", 0o644));
    assert_eq!(found(&fs, &home(".run")), Found::Nothing);
    unchanged(&fs, &stays().block("~/.block", b"lines\n"));
}

// claim: DEP-73
#[test]
fn a_released_path_can_come_back_and_a_rollback_reaches_it() {
    let fs = deployed();
    released(&fs, &["~/.link"]);
    // Managed again, its origin is the file that was left.
    let (_, report) = rollback(&fs, Some(1)).unwrap();
    assert!(report.left.is_empty(), "{report:?}");
    assert_eq!(found(&fs, &home(".link")), stable(".link"));
    let (_, report) = rollback(&fs, Some(2)).unwrap();
    assert!(report.left.is_empty(), "{report:?}");
    assert_eq!(found(&fs, &home(".link")), file("linked\n", 0o644));
    // An edit made since is not replaced by the way back.
    write(&fs, &home(".link"), b"mine\n", 0o644);
    let (_, report) = rollback(&fs, Some(1)).unwrap();
    assert_eq!(report.left.len(), 1, "{report:?}");
    assert_eq!(found(&fs, &home(".link")), file("mine\n", 0o644));
}

// claim: DEP-73
#[test]
fn an_external_link_becomes_the_link_itself() {
    let fs = world();
    let plan = stays().external("~/.ext", "/opt/tool");
    apply(&fs, &plan).unwrap();
    released(&fs, &["~/.ext"]);
    assert_eq!(found(&fs, &home(".ext")), Found::Link("/opt/tool".into()));
    unchanged(&fs, &stays());
}

// claim: DEP-73
#[test]
fn what_cannot_be_let_go_is_refused_and_left() {
    let fs = world();
    let plan = stays()
        .command("~/.local/bin/rg", b"#!/bin/sh\n")
        .block("~/.block", b"lines\n");
    apply(&fs, &plan).unwrap();
    let before = found(&fs, &home(".local/bin/rg"));
    let error = release(&fs, &["~/.local/bin/rg"]).unwrap_err();
    assert!(
        matches!(
            error,
            DeployError::Unreleasable {
                why: Unreleasable::Command,
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(found(&fs, &home(".local/bin/rg")), before);

    let Found::File(text, mode) = found(&fs, &home(".block")) else {
        panic!("no file");
    };
    let half: Vec<u8> = text[..text.len() / 2].to_vec();
    write(&fs, &home(".block"), &half, mode);
    let error = release(&fs, &["~/.block"]).unwrap_err();
    assert!(matches!(error, DeployError::MalformedBlock(_)), "{error:?}");
    assert_eq!(found(&fs, &home(".block")), Found::File(half, mode));

    assert_eq!(phase(&fs), Phase::Settled { current: Some(1) });
    assert!(release(&fs, &["~/.nothing"]).unwrap().is_none());
}

/// Stop it anywhere: recovery ends in one of the two generations, the paths
/// show the same in both, and nothing that was there is lost.
fn every_cut(kinds: CrashKinds, asked: &[&str]) {
    let initial = deployed().settled();
    let explored = explore(
        &initial,
        kinds,
        PendingBound(14),
        |fs| {
            release(fs, asked)
                .map(|_| ())
                .map_err(|error| io(fs, error))
        },
        |image, _| {
            let (settled, _) = recovered(&image).map_err(|error| format!("recovery: {error}"))?;
            let gone = match settled.current() {
                Some(1) => false,
                Some(2) => true,
                other => return Err(format!("settled in {other:?}")),
            };
            for (path, expected, there) in let_go(&image) {
                if !asked.contains(&format!("~/{path}").as_str()) {
                    continue;
                }
                match (gone, path) {
                    (true, _) if there != expected => {
                        return Err(format!("{path}: {there:?}"));
                    }
                    (false, ".link") if there != stable(".link") => {
                        return Err(format!("{path}: {there:?}"));
                    }
                    _ => {}
                }
            }
            if !kept(&image, b"first\n") {
                return Err("the first file is lost".to_owned());
            }
            if gone && !records(&image).iter().any(|r| r.kind == Kind::Unrestored) {
                return Err("nothing says where the first file is".to_owned());
            }
            if !gone {
                let applied = apply(&image, &every_mode()).map_err(|error| error.to_string())?;
                if !matches!(applied, Applied::Unchanged { .. }) {
                    return Err(format!("not settled: {applied:?}"));
                }
            }
            Ok(())
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.cuts > 20, "{explored:?}");
}

// claim: DEP-73
#[test]
fn a_released_link_survives_every_kill() {
    every_cut(CrashKinds::Kill, &["~/.link"]);
}

// claim: DEP-73
#[test]
fn a_released_link_survives_every_power_loss() {
    every_cut(CrashKinds::PowerLoss, &["~/.link"]);
}

// claim: DEP-73
// claim: DEP-74
#[test]
fn every_mode_survives_every_kill() {
    every_cut(CrashKinds::Kill, &ALL);
}
