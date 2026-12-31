//! Spec: docs/spec/patch.md
//!
//! Some keys of a file whose other keys are a program's.

mod support;

use gripsack_engine::deploy::interpret::Kind;
use gripsack_engine::deploy::{Applied, ConvergeReport, DeployError, Unpatched};
use gripsack_engine::port::{
    Boundary, CrashKinds, ExternalWrite, FsRead, MemFs, PendingBound, Permissions, explore,
};
use gripsack_manifest::document::Format;
use support::deploy::*;

const FILE: &str = "~/.app.json";

fn text(fs: &MemFs) -> String {
    match found(fs, &home(".app.json")) {
        Found::File(bytes, _) => String::from_utf8(bytes).unwrap(),
        other => panic!("{other:?}"),
    }
}

fn mine(fs: &MemFs, text: &str) {
    write(fs, &home(".app.json"), text.as_bytes(), 0o644);
}

fn json(keys: &[(&[&str], &str)]) -> Plan {
    Plan::new().patch(FILE, Format::Json, keys)
}

fn converged(applied: Applied) -> ConvergeReport {
    match applied {
        Applied::Converged { report, .. } => report,
        other => panic!("not converged: {other:?}"),
    }
}

fn clean(fs: &MemFs, plan: &Plan) {
    let report = converged(apply(fs, plan).unwrap());
    assert!(
        report.left.is_empty() && report.warnings.is_empty(),
        "{report:?}"
    );
}

fn unchanged(fs: &MemFs, plan: &Plan) {
    let applied = apply(fs, plan).unwrap();
    assert!(matches!(applied, Applied::Unchanged { .. }), "{applied:?}");
}

/// Refused, and which keys are named.
#[track_caller]
fn refused(fs: &MemFs, plan: &Plan, keys: &[&str]) {
    let before = text(fs);
    match apply(fs, plan).unwrap() {
        Applied::Refused(drifted) => {
            assert_eq!(drifted.len(), 1, "{drifted:?}");
            assert_eq!(drifted[0].keys, keys);
        }
        other => panic!("not refused: {other:?}"),
    }
    assert_eq!(text(fs), before);
}

const SETTINGS: &str = "{
  // the window
  \"window\": {\"x\": 1},
  \"theme\": \"light\"
}
";

// claim: DEP-71
#[test]
fn a_patch_keeps_every_key_that_is_not_its_own() {
    let fs = world();
    mine(&fs, SETTINGS);
    let plan = json(&[(&["size"], "14"), (&["ui", "bar"], "true")]);
    clean(&fs, &plan);
    let patched = SETTINGS.replace(
        "\"light\"\n",
        "\"light\",\n  \"size\": 14,\n  \"ui\": {\"bar\": true}\n",
    );
    assert_eq!(text(&fs), patched);
    unchanged(&fs, &plan);

    // The program writes its own keys, in its own way: no drift.
    let moved = "{\"ui\":{\"bar\":true,\"x\":2},\"size\":14,\"window\":{\"x\":9},\"last\":\"now\"}";
    mine(&fs, moved);
    unchanged(&fs, &plan);

    // Another value of one key, and a key less.
    clean(&fs, &json(&[(&["size"], "15")]));
    assert_eq!(
        text(&fs),
        "{\"ui\":{\"x\":2},\"size\":15,\"window\":{\"x\":9},\"last\":\"now\"}"
    );
    clean(&fs, &Plan::new());
    assert_eq!(
        text(&fs),
        "{\"ui\":{\"x\":2},\"window\":{\"x\":9},\"last\":\"now\"}"
    );
}

// claim: DEP-71
#[test]
fn a_key_gives_back_what_it_had() {
    let fs = world();
    mine(&fs, SETTINGS);
    let dark = json(&[(&["theme"], "\"dark\"")]);
    refused(&fs, &dark, &["theme"]);
    let report = converged(take_over(&fs, &dark).unwrap());
    assert!(report.warnings.is_empty(), "{report:?}");
    assert_eq!(text(&fs), SETTINGS.replace("light", "dark"));
    // Through another value, and a rollback, it is still the first one.
    clean(&fs, &json(&[(&["theme"], "\"blue\"")]));
    clean(&fs, &Plan::new());
    assert_eq!(text(&fs), SETTINGS);
    let (_, report) = rollback(&fs, Some(1)).unwrap();
    assert!(report.left.is_empty(), "{report:?}");
    assert_eq!(text(&fs), SETTINGS.replace("light", "dark"));
    rollback(&fs, Some(3)).unwrap();
    assert_eq!(text(&fs), SETTINGS);
    // A value that was equal is the user's too, and stays.
    clean(&fs, &json(&[(&["theme"], "\"light\"")]));
    clean(&fs, &Plan::new());
    assert_eq!(text(&fs), SETTINGS);
}

// claim: DEP-71
#[test]
fn a_key_someone_changed_is_drift_and_is_never_undone_over() {
    let fs = world();
    mine(&fs, "{\"a\": 0, \"b\": 0}\n");
    let plan = json(&[(&["a"], "1"), (&["b"], "1")]);
    converged(take_over(&fs, &plan).unwrap());
    mine(&fs, "{\"a\": 2, \"b\": 1}\n");
    match apply(&fs, &plan).unwrap() {
        Applied::Drifted { report, .. } => assert_eq!(report.left.len(), 1),
        other => panic!("{other:?}"),
    }
    refused(&fs, &json(&[(&["a"], "3"), (&["b"], "1")]), &["a"]);
    // Taken over, their value is kept, and named.
    converged(take_over(&fs, &plan).unwrap());
    assert_eq!(text(&fs), "{\"a\": 1, \"b\": 1}\n");
    assert!(kept(&fs, b"{\n  \"a\": 2\n}\n"));
    // Changed once more and no longer owned: theirs stays, and what the key
    // had before Gripsack has a record.
    mine(&fs, "{\"a\": 5, \"b\": 1}\n");
    converged(apply(&fs, &Plan::new()).unwrap());
    assert_eq!(text(&fs), "{\"a\": 5, \"b\": 0}\n");
    let records = records(&fs);
    let unrestored = records
        .iter()
        .find(|record| record.kind == Kind::Unrestored)
        .unwrap();
    assert_eq!(unrestored.destination, FILE);
    assert!(kept(&fs, b"{\n  \"a\": 0\n}\n"));
}

// claim: DEP-71
#[test]
fn a_key_that_is_gone_is_written_again() {
    let fs = world();
    let plan = json(&[(&["a"], "1")]);
    clean(&fs, &plan);
    assert_eq!(text(&fs), "{\n  \"a\": 1\n}\n");
    mine(&fs, "{\"b\": 2}\n");
    clean(&fs, &plan);
    assert_eq!(text(&fs), "{\"b\": 2, \"a\": 1}\n");
    remove(&fs, &home(".app.json"));
    clean(&fs, &plan);
    assert_eq!(text(&fs), "{\n  \"a\": 1\n}\n");
}

// claim: DEP-71
#[test]
fn a_key_takes_the_place_of_one_above_or_below_it() {
    let fs = world();
    mine(&fs, "{\"a\": {\"b\": 0, \"c\": 0}}\n");
    let below = json(&[(&["a", "b"], "1")]);
    let above = json(&[(&["a"], "[1]")]);
    converged(take_over(&fs, &below).unwrap());
    // The keys that go are undone first: `a` had both of the user's.
    converged(take_over(&fs, &above).unwrap());
    assert_eq!(text(&fs), "{\"a\": [1]}\n");
    converged(take_over(&fs, &below).unwrap());
    assert_eq!(text(&fs), "{\"a\": {\"b\": 1, \"c\": 0}}\n");
    clean(&fs, &Plan::new());
    assert_eq!(text(&fs), "{\"a\": {\"b\": 0, \"c\": 0}}\n");
}

// claim: DEP-71
#[test]
fn a_key_that_went_is_forgotten() {
    let fs = world();
    mine(&fs, "{\"a\": 0}\n");
    converged(take_over(&fs, &json(&[(&["a"], "1"), (&["b"], "1")])).unwrap());
    clean(&fs, &json(&[(&["b"], "1")]));
    // The value Gripsack once wrote is the user's now, and stays.
    mine(&fs, "{\"a\": 1, \"b\": 1}\n");
    clean(&fs, &json(&[(&["b"], "2")]));
    clean(&fs, &Plan::new());
    assert_eq!(text(&fs), "{\"a\": 1}\n");
}

// claim: DEP-71
#[test]
fn a_rollback_replaces_only_what_it_replaced_before() {
    let fs = world();
    mine(&fs, "{\"a\": 0}\n");
    converged(take_over(&fs, &json(&[(&["a"], "1")])).unwrap());
    clean(&fs, &json(&[(&["b"], "1")]));
    mine(&fs, "{\"a\": 7, \"b\": 1}\n");
    // `a` is another value than the one generation 1 replaced.
    let (_, report) = rollback(&fs, Some(1)).unwrap();
    assert_eq!(report.left.len(), 1, "{report:?}");
    assert_eq!(text(&fs), "{\"a\": 7, \"b\": 1}\n");
    // Gripsack still has `b`, and takes it back with the next switch.
    clean(&fs, &Plan::new());
    assert_eq!(text(&fs), "{\"a\": 7}\n");
}

// claim: DEP-72
#[test]
fn what_cannot_be_patched_is_refused_and_left() {
    let plan = json(&[(&["a", "b"], "1")]);
    for bytes in ["{\"a\": ", "[1]", "{\"a\": 1}", "{\"a\": {}, \"a\": {}}"] {
        let fs = world();
        mine(&fs, bytes);
        let error = take_over(&fs, &plan).unwrap_err();
        assert_eq!(error.code(), "E0519", "{error}");
        assert_eq!(text(&fs), bytes);
    }
    // One that was cut since: converge leaves it.
    let fs = world();
    clean(&fs, &plan);
    mine(&fs, "{\"a\": ");
    let (_, report) = {
        clean_error(&fs, &plan);
        rollback_to_nothing(&fs)
    };
    assert!(report.left.is_empty(), "{report:?}");
    assert_eq!(text(&fs), "{\"a\": ");
}

fn clean_error(fs: &MemFs, plan: &Plan) {
    assert_eq!(apply(fs, plan).unwrap_err().code(), "E0519");
}

fn rollback_to_nothing(fs: &MemFs) -> ((), ConvergeReport) {
    ((), converged(apply(fs, &Plan::new()).unwrap()))
}

// claim: DEP-72
#[test]
fn a_path_comes_to_a_patch_from_nothing_else() {
    let patch = json(&[(&["a"], "1")]);
    let toml = Plan::new().patch(FILE, Format::Toml, &[(&["a"], "1")]);
    for other in [
        Plan::new().copy(FILE, b"{}\n", false),
        Plan::new().link(FILE, b"{}\n"),
        Plan::new().block(FILE, b"x\n"),
        toml,
    ] {
        for (first, second) in [(&patch, &other), (&other, &patch)] {
            let fs = world();
            clean(&fs, first);
            let before = found(&fs, &home(".app.json"));
            let error = take_over(&fs, second).unwrap_err();
            assert!(
                matches!(
                    &error,
                    DeployError::Unpatched {
                        why: Unpatched::Mode { .. },
                        ..
                    }
                ),
                "{error}"
            );
            assert_eq!(found(&fs, &home(".app.json")), before);
        }
    }
    let fs = world();
    fs_link(&fs);
    let error = take_over(&fs, &patch).unwrap_err();
    assert!(matches!(
        error,
        DeployError::Unpatched {
            why: Unpatched::NotAFile,
            ..
        }
    ));
}

fn fs_link(fs: &MemFs) {
    use gripsack_engine::port::Fs;
    fs.symlink(
        &dir(fs, HOME).unwrap(),
        &name(".app.json"),
        std::path::Path::new("/elsewhere"),
    )
    .unwrap();
}

// claim: DEP-71
#[test]
fn toml_and_ini_are_patched_the_same_way() {
    for (format, before, keys, after) in [
        (
            Format::Toml,
            "# mine\n[a]\nx = 1 # one\n",
            (&["a", "y"][..], "2"),
            "# mine\n[a]\nx = 1 # one\ny = 2\n",
        ),
        (
            Format::Ini,
            "; mine\n[a]\n\tx = 1\n",
            (&["a", "y"][..], "2"),
            "; mine\n[a]\n\tx = 1\n\ty = 2\n",
        ),
    ] {
        let fs = world();
        mine(&fs, before);
        clean(&fs, &Plan::new().patch(FILE, format, &[keys]));
        assert_eq!(text(&fs), after);
        clean(&fs, &Plan::new());
        assert_eq!(text(&fs), before);
    }
}

/// The value at one key of the document, whatever else it holds.
fn at(fs: &MemFs, key: &str) -> Option<String> {
    let tree = gripsack_manifest::document::read(Format::Json, &text(fs)).unwrap();
    tree.get(&[key.to_owned()])
        .unwrap()
        .map(|found| found.literal(Format::Json))
}

/// A write by the program at every operation of the switch, before it and
/// through it: the program's own key is never lost, and the owned one
/// converges.
// claim: DEP-71
#[test]
fn a_program_that_writes_meanwhile_loses_nothing() {
    let initial = world();
    mine(&initial, "{\"a\": 0, \"app\": 1}\n");
    converged(take_over(&initial, &json(&[(&["a"], "1")])).unwrap());
    let initial = initial.settled();
    let next = json(&[(&["a"], "2")]);
    let dry = initial.snapshot();
    let start = dry.operations().len();
    apply(&dry, &next).unwrap();
    let operations = dry.operations();
    let end = operations.len();
    let exchanged = |op: &gripsack_engine::port::Operation| op.boundary == Some(Boundary::Exchange);
    let last = operations
        .iter()
        .skip(start)
        .filter(|op| exchanged(op))
        .count();
    assert!(last > 0);
    let mut raced = 0;
    for cut in start..end {
        let fs = initial.snapshot();
        fs.inject(
            cut,
            ExternalWrite {
                dir: dir(&fs, HOME).unwrap(),
                name: name(".app.json"),
                bytes: b"{\"a\": 1, \"app\": 2}\n".to_vec(),
                permissions: Permissions::new(0o644),
                inside: None,
            },
        );
        let applied = apply(&fs, &next);
        if fs.injection_pending() {
            continue;
        }
        applied.unwrap();
        raced += 1;
        assert_eq!(at(&fs, "app").as_deref(), Some("2"), "at {cut}");
        // Written after the switch, it has the old value: seen the next time.
        apply(&fs, &next).unwrap();
        let ours = at(&fs, "a");
        assert!(
            ours.as_deref() == Some("2") || ours.as_deref() == Some("1"),
            "at {cut}: {ours:?}"
        );
        assert!(
            fs.metadata(&dir(&fs, HOME).unwrap(), &name(".app.json"))
                .is_ok()
        );
    }
    assert!(raced > 5, "{raced}");
}

/// A document cut in half, written at every operation: it is left as it is,
/// and the switch ends.
// claim: DEP-72
#[test]
fn a_program_caught_half_way_is_left() {
    let initial = world();
    mine(&initial, "{\"app\": 1}\n");
    let initial = initial.settled();
    let plan = json(&[(&["a"], "1")]);
    let dry = initial.snapshot();
    let start = dry.operations().len();
    apply(&dry, &plan).unwrap();
    for cut in start..dry.operations().len() {
        let fs = initial.snapshot();
        fs.inject(
            cut,
            ExternalWrite {
                dir: dir(&fs, HOME).unwrap(),
                name: name(".app.json"),
                bytes: b"{\"app\": ".to_vec(),
                permissions: Permissions::new(0o644),
                inside: None,
            },
        );
        match apply(&fs, &plan) {
            Ok(_) => {}
            Err(error) => assert_eq!(error.code(), "E0519", "at {cut}: {error}"),
        }
        assert_eq!(
            phase(&fs),
            gripsack_engine::deploy::Phase::Settled {
                current: current(&fs),
            },
            "at {cut}"
        );
        if !fs.injection_pending() {
            assert_eq!(text(&fs), "{\"app\": ", "at {cut}");
        }
    }
}

fn current(fs: &MemFs) -> Option<u64> {
    match phase(fs) {
        gripsack_engine::deploy::Phase::Settled { current } => current,
        gripsack_engine::deploy::Phase::Converging { .. } => None,
    }
}

/// Stop the switch anywhere: recovery ends in one of the two generations
/// with the program's key as it was, and undoing it gives the user's back.
fn every_cut(kinds: CrashKinds, from: &Plan, to: &Plan, ends: [&str; 2]) {
    let initial = world();
    mine(&initial, "{\"a\": 0, \"app\": 1}\n");
    converged(take_over(&initial, from).unwrap());
    let initial = initial.settled();
    let explored = explore(
        &initial,
        kinds,
        PendingBound(14),
        |fs| take_over(fs, to).map(|_| ()).map_err(|error| io(fs, error)),
        |image, _| {
            let (settled, _) = recovered(&image).map_err(|error| format!("recovery: {error}"))?;
            let (plan, end) = match settled.current() {
                Some(1) => (from, ends[0]),
                Some(2) => (to, ends[1]),
                other => return Err(format!("settled in {other:?}")),
            };
            if text(&image) != end {
                return Err(format!("recovered to {:?}", text(&image)));
            }
            let applied = apply(&image, plan).map_err(|error| error.to_string())?;
            if !matches!(applied, Applied::Unchanged { .. }) {
                return Err(format!("not settled: {applied:?}"));
            }
            apply(&image, &Plan::new()).map_err(|error| error.to_string())?;
            if text(&image) != "{\"a\": 0, \"app\": 1}\n" {
                return Err(format!("undone: {:?}", text(&image)));
            }
            Ok(())
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.cuts > 20, "{explored:?}");
}

fn new_value(kinds: CrashKinds) {
    every_cut(
        kinds,
        &json(&[(&["a"], "1")]),
        &json(&[(&["a"], "2"), (&["b"], "2")]),
        [
            "{\"a\": 1, \"app\": 1}\n",
            "{\"a\": 2, \"app\": 1, \"b\": 2}\n",
        ],
    );
}

fn going_key(kinds: CrashKinds) {
    every_cut(
        kinds,
        &json(&[(&["a"], "1"), (&["b"], "1")]),
        &json(&[(&["b"], "1")]),
        [
            "{\"a\": 1, \"app\": 1, \"b\": 1}\n",
            "{\"a\": 0, \"app\": 1, \"b\": 1}\n",
        ],
    );
}

// claim: DEP-71
#[test]
fn a_new_value_survives_every_kill() {
    new_value(CrashKinds::Kill);
}

// claim: DEP-71
#[test]
fn a_new_value_survives_every_power_loss() {
    new_value(CrashKinds::PowerLoss);
}

// claim: DEP-71
#[test]
fn a_key_that_goes_survives_every_kill() {
    going_key(CrashKinds::Kill);
}

// claim: DEP-71
#[test]
fn a_key_that_goes_survives_every_power_loss() {
    going_key(CrashKinds::PowerLoss);
}
