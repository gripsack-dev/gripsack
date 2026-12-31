//! Spec: docs/spec/deploy.md
//!
//! Destinations above and below each other across a switch: a directory goes
//! from one link to a link for each file and back in one command, and the
//! directories Gripsack made go when nothing needs them.

mod support;

use gripsack_engine::deploy::interpret::Kind;
use gripsack_engine::deploy::{Applied, ConvergeReport, DeployError, InTheWay, Phase};
use gripsack_engine::port::{CrashKinds, MemFs, PendingBound, explore};
use gripsack_engine::store::directory;
use support::deploy::*;

const WHOLE: &str = "~/.config/plugin";

fn entry(rel: &str, bytes: &[u8]) -> directory::Entry {
    directory::Entry {
        rel: rel.to_owned(),
        kind: directory::Kind::File {
            bytes: bytes.to_vec(),
            executable: false,
        },
    }
}

fn whole() -> Plan {
    Plan::new().whole(WHOLE, vec![entry("a", b"a\n"), entry("sub/b", b"b\n")])
}

fn leaves() -> Plan {
    Plan::new()
        .link("~/.config/plugin/a", b"a\n")
        .copy("~/.config/plugin/sub/b", b"b\n", false)
}

/// The same with one file, for power loss: every subset of what is not
/// synced yet is an image of its own.
fn small() -> (Plan, Plan) {
    (
        Plan::new().whole("~/.p", vec![entry("b", b"b\n")]),
        Plan::new().copy("~/.p/b", b"b\n", false),
    )
}

fn nothing() -> Plan {
    Plan::new()
}

fn converged(applied: Applied) -> ConvergeReport {
    match applied {
        Applied::Converged { report, .. } => report,
        other => panic!("not converged: {other:?}"),
    }
}

/// A clean apply: nothing left, nothing to say.
fn clean(fs: &MemFs, plan: &Plan) {
    let report = converged(apply(fs, plan).unwrap());
    assert!(
        report.left.is_empty() && report.warnings.is_empty(),
        "{report:?}"
    );
}

fn blocked(result: Result<Applied, DeployError>) -> (String, String, InTheWay) {
    match result.unwrap_err() {
        DeployError::Blocked {
            path,
            destination,
            why,
        } => (path, destination, why),
        other => panic!("not in the way: {other}"),
    }
}

fn is_whole(fs: &MemFs) -> bool {
    found(fs, &home(".config/plugin")) == stable(".config/plugin")
}

fn is_copy(fs: &MemFs, leaf: &str) -> bool {
    found(fs, &home(leaf)) == Found::File(b"b\n".to_vec(), 0o644)
}

fn is_leaves(fs: &MemFs) -> bool {
    found(fs, &home(".config/plugin/a")) == stable(".config/plugin/a")
        && is_copy(fs, ".config/plugin/sub/b")
}

fn is_small_whole(fs: &MemFs) -> bool {
    found(fs, &home(".p")) == stable(".p")
}

fn is_small_leaves(fs: &MemFs) -> bool {
    is_copy(fs, ".p/b")
}

// claim: DEP-64
#[test]
fn a_directory_switches_between_one_link_and_its_leaves() {
    let fs = world();
    clean(&fs, &whole());
    assert!(is_whole(&fs));
    clean(&fs, &leaves());
    assert!(is_leaves(&fs), "{:?}", tree(&fs, "/home/u"));
    clean(&fs, &whole());
    assert!(is_whole(&fs));
    // And back again by rollback, in one command each.
    for (to, check) in [
        (2, is_leaves as fn(&MemFs) -> bool),
        (1, is_whole),
        (2, is_leaves),
    ] {
        let (settled, report) = rollback(&fs, Some(to)).unwrap();
        assert_eq!(settled.current(), Some(to));
        assert!(report.left.is_empty() && report.warnings.is_empty());
        assert!(check(&fs), "{to}: {:?}", tree(&fs, "/home/u"));
    }
    assert!(temporaries(&fs).is_empty());
}

// claim: DEP-64
#[test]
fn a_file_and_what_is_below_it_switch() {
    let fs = world();
    let file = Plan::new().copy("~/.tool", b"one\n", false);
    let below = Plan::new().copy("~/.tool/conf/x", b"x\n", false);
    clean(&fs, &file);
    clean(&fs, &below);
    assert_eq!(
        found(&fs, &home(".tool/conf/x")),
        Found::File(b"x\n".to_vec(), 0o644)
    );
    clean(&fs, &file);
    assert_eq!(
        found(&fs, &home(".tool")),
        Found::File(b"one\n".to_vec(), 0o644)
    );
}

// claim: DEP-63
#[test]
fn directories_gripsack_made_go_when_they_are_empty() {
    let fs = world();
    mkdir(&fs, ".mine");
    let plan = Plan::new()
        .copy("~/.made/deep/x", b"x\n", false)
        .copy("~/.made/y", b"y\n", false)
        .copy("~/.mine/sub/z", b"z\n", false);
    clean(&fs, &plan);
    // What is still needed stays, the rest goes.
    clean(&fs, &Plan::new().copy("~/.made/y", b"y\n", false));
    assert_eq!(found(&fs, &home(".made/deep")), Found::Nothing);
    assert_eq!(found(&fs, &home(".mine/sub")), Found::Nothing);
    // The user's directory is not Gripsack's, empty as it is.
    assert_eq!(found(&fs, &home(".mine")), Found::Dir);
    clean(&fs, &nothing());
    assert_eq!(found(&fs, &home(".made")), Found::Nothing);
    assert_eq!(found(&fs, &home(".mine")), Found::Dir);
}

// claim: DEP-63
#[test]
fn a_directory_the_user_put_something_in_stays_theirs() {
    let fs = world();
    let plan = Plan::new().copy("~/.made/deep/x", b"x\n", false);
    clean(&fs, &plan);
    write(&fs, &home(".made/mine"), b"mine\n", 0o600);
    clean(&fs, &nothing());
    assert_eq!(names(&fs, &home(".made")), ["mine"]);
    // From now on it is theirs, also when it is empty.
    clean(&fs, &plan);
    remove(&fs, &home(".made/mine"));
    clean(&fs, &nothing());
    assert_eq!(found(&fs, &home(".made")), Found::Dir);
    assert!(names(&fs, &home(".made")).is_empty());
}

// claim: DEP-64
#[test]
fn a_directory_with_a_file_of_the_users_is_taken_over_whole() {
    let fs = world();
    clean(&fs, &leaves());
    write(&fs, &home(".config/plugin/mine"), b"mine\n", 0o600);
    let error = apply(&fs, &whole()).unwrap_err();
    assert_eq!(error.code(), "E0506", "{error}");
    assert!(is_leaves(&fs));
    converged(take_over(&fs, &whole()).unwrap());
    assert!(is_whole(&fs));
    assert!(
        tree(&fs, "/home/u").iter().any(|path| {
            path.contains("gripsack-kept-")
                && found(&fs, path) == Found::File(b"mine\n".to_vec(), 0o600)
        }),
        "{:?}",
        tree(&fs, "/home/u")
    );
}

/// The file that was at a leaf before Gripsack would return below the link:
/// refused, then kept in the state directory with consent.
// claim: DEP-65
#[test]
fn an_origin_in_the_way_needs_consent_and_is_kept() {
    let fs = world();
    write(&fs, &home(".config/plugin/a"), b"first\n", 0o640);
    converged(take_over(&fs, &leaves()).unwrap());
    let before = tree(&fs, "/");
    assert_eq!(
        blocked(apply(&fs, &whole())),
        (
            "~/.config/plugin/a".to_owned(),
            WHOLE.to_owned(),
            InTheWay::Origin
        )
    );
    assert_eq!(tree(&fs, "/"), before);
    let report = converged(take_over(&fs, &whole()).unwrap());
    assert!(is_whole(&fs));
    assert!(report.left.is_empty(), "{report:?}");
    let records: Vec<_> = records(&fs)
        .into_iter()
        .filter(|record| record.destination == "~/.config/plugin/a")
        .collect();
    assert!(
        matches!(&records[..], [record] if record.kind == Kind::Unrestored && record.perm == 0o640),
        "{records:?}"
    );
    assert!(kept(&fs, b"first\n"));
    // A rollback has no way to consent.
    let fs = world();
    clean(&fs, &whole());
    clean(&fs, &nothing());
    write(&fs, &home(".config/plugin/a"), b"first\n", 0o640);
    converged(take_over(&fs, &leaves()).unwrap());
    let error = rollback(&fs, Some(1)).unwrap_err();
    assert_eq!(error.code(), "E0518", "{error}");
    assert!(is_leaves(&fs));
}

/// A file that is not Gripsack's where a directory has to be: consent does
/// not cover it, for nobody named it.
// claim: DEP-65
#[test]
fn a_file_of_the_users_in_the_way_is_never_replaced() {
    let fs = world();
    write(&fs, &home(".config"), b"a file\n", 0o644);
    for result in [apply(&fs, &leaves()), take_over(&fs, &leaves())] {
        let (path, _, why) = blocked(result);
        assert_eq!((path.as_str(), why), ("~/.config", InTheWay::Theirs));
    }
    assert_eq!(phase(&fs), Phase::Settled { current: None });

    // An edit of a managed file above what comes.
    let fs = world();
    clean(&fs, &Plan::new().copy("~/.tool", b"one\n", false));
    write(&fs, &home(".tool"), b"edited\n", 0o644);
    let below = Plan::new().copy("~/.tool/x", b"x\n", false);
    for result in [apply(&fs, &below), take_over(&fs, &below)] {
        assert_eq!(blocked(result).2, InTheWay::Theirs);
    }
    assert_eq!(
        found(&fs, &home(".tool")),
        Found::File(b"edited\n".to_vec(), 0o644)
    );

    // Another case may be the same directory or not.
    let fs = world();
    clean(&fs, &whole());
    let other = Plan::new().link("~/.config/Plugin/a", b"a\n");
    assert_eq!(blocked(take_over(&fs, &other)).2, InTheWay::Spelling);
    assert!(is_whole(&fs));
}

fn mkdir(fs: &MemFs, leaf: &str) {
    use gripsack_engine::port::{Fs, Permissions};
    let parent = dir(fs, "/home/u").unwrap();
    fs.create_dir(&parent, &name(leaf), Permissions::new(0o755))
        .unwrap();
}

/// The working files a kill left, which recovery keeps where they are.
fn working(fs: &MemFs) -> Vec<String> {
    let mut found = tree(fs, "/home/u");
    found.retain(|path| path.contains("gripsack-kept-"));
    found
}

/// A plan and whether the home is as it says.
type Side = (Plan, fn(&MemFs) -> bool);

/// Stop the switch from `from` to `to` anywhere: recovery ends in one of the
/// two. Where a file it keeps is in the way, removing that and applying again
/// does. Undoing it leaves the home as it was at first.
fn every_cut(kinds: CrashKinds, old: Side, new: Side) {
    let ((from, old), (to, new)) = (old, new);
    let (from, to) = (&from, &to);
    let initial = world();
    let first = tree(&initial, "/home/u");
    clean(&initial, from);
    let initial = initial.settled();
    let explored = explore(
        &initial,
        kinds,
        PendingBound(14),
        |fs| apply(fs, to).map(|_| ()).map_err(|error| io(fs, error)),
        |image, _| {
            let (settled, report) =
                recovered(&image).map_err(|error| format!("recovery: {error}"))?;
            let (plan, check) = match settled.current() {
                Some(1) => (from, old),
                Some(2) => (to, new),
                other => return Err(format!("settled in {other:?}")),
            };
            let kept = working(&image);
            if !check(&image) && (kept.is_empty() || report.left.is_empty()) {
                return Err(format!("{settled:?}: {:?}", tree(&image, "/home/u")));
            }
            for path in &kept {
                remove(&image, path);
            }
            apply(&image, plan).map_err(|error| error.to_string())?;
            if !check(&image) {
                return Err(format!("{settled:?}, again: {:?}", tree(&image, "/home/u")));
            }
            let report = converged(apply(&image, &nothing()).map_err(|error| error.to_string())?);
            let left = tree(&image, "/home/u");
            if left != first || !report.left.is_empty() {
                return Err(format!("{settled:?} left {left:?}, {report:?}"));
            }
            Ok(())
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.cuts > 30, "{explored:?}");
}

// claim: DEP-64
// claim: DEP-63
#[test]
fn from_one_link_to_leaves_survives_every_cut() {
    every_cut(CrashKinds::Kill, (whole(), is_whole), (leaves(), is_leaves));
    let (one, each) = small();
    every_cut(
        CrashKinds::PowerLoss,
        (one, is_small_whole),
        (each, is_small_leaves),
    );
}

// claim: DEP-64
// claim: DEP-63
#[test]
fn from_leaves_to_one_link_survives_every_cut() {
    every_cut(CrashKinds::Kill, (leaves(), is_leaves), (whole(), is_whole));
    let (one, each) = small();
    every_cut(
        CrashKinds::PowerLoss,
        (each, is_small_leaves),
        (one, is_small_whole),
    );
}
