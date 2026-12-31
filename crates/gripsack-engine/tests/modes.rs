//! Spec: docs/spec/deploy.md
//!
//! The modes a destination can have beside a link, a copy and a block: a
//! seed is written once and is the user's from then on, absence takes a path
//! away and gives it back, and a private copy is never readable by others.

mod support;

use gripsack_engine::deploy::generation::Mode;
use gripsack_engine::deploy::{Applied, ConvergeReport};
use gripsack_engine::port::{CrashKinds, MemFs, PendingBound, explore};
use support::deploy::*;

const FILE: &str = "~/.conf";

fn at(fs: &MemFs) -> Found {
    found(fs, &home(".conf"))
}

fn file(bytes: &[u8], perm: u32) -> Found {
    Found::File(bytes.to_vec(), perm)
}

fn seed(bytes: &[u8]) -> Plan {
    Plan::new().seed(FILE, bytes)
}

fn copy(bytes: &[u8]) -> Plan {
    Plan::new().copy(FILE, bytes, false)
}

fn absent() -> Plan {
    Plan::new().absent(FILE)
}

fn secret(bytes: &[u8]) -> Plan {
    copy(bytes).private()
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

fn unchanged(fs: &MemFs, plan: &Plan) {
    let applied = apply(fs, plan).unwrap();
    assert!(matches!(applied, Applied::Unchanged { .. }), "{applied:?}");
}

/// Refused, or left as it is where nothing else of the generation changes.
fn drifts(fs: &MemFs, plan: &Plan) {
    match apply(fs, plan).unwrap() {
        Applied::Refused(drifted) => assert_eq!(drifted.len(), 1, "{drifted:?}"),
        Applied::Drifted { report, .. } => assert_eq!(report.left.len(), 1, "{report:?}"),
        other => panic!("not refused: {other:?}"),
    }
}

// claim: DEP-66
#[test]
fn a_seed_is_written_once_and_is_the_users() {
    let fs = world();
    clean(&fs, &seed(b"one\n"));
    assert_eq!(at(&fs), file(b"one\n", 0o644));
    // An edit is no drift, whatever its bytes and bits are.
    write(&fs, &home(".conf"), b"mine\n", 0o600);
    unchanged(&fs, &seed(b"one\n"));
    clean(&fs, &seed(b"two\n"));
    assert_eq!(at(&fs), file(b"mine\n", 0o600));
    // Not managed any more: an edited file stays.
    clean(&fs, &Plan::new());
    assert_eq!(at(&fs), file(b"mine\n", 0o600));
}

// claim: DEP-66
#[test]
fn an_untouched_seed_goes_with_its_entry() {
    let fs = world();
    clean(&fs, &seed(b"one\n"));
    // The workspace's file changes; what was written is still the first one.
    clean(&fs, &seed(b"two\n"));
    assert_eq!(at(&fs), file(b"one\n", 0o644));
    clean(&fs, &Plan::new());
    assert_eq!(at(&fs), Found::Nothing);
    // A rollback writes that generation's file, and removes it again.
    rollback(&fs, Some(2)).unwrap();
    assert_eq!(at(&fs), file(b"two\n", 0o644));
    rollback(&fs, Some(3)).unwrap();
    assert_eq!(at(&fs), Found::Nothing);
}

// claim: DEP-66
#[test]
fn a_seed_that_finds_a_file_never_has_it() {
    for bytes in [b"mine\n", b"seed\n"] {
        let fs = world();
        write(&fs, &home(".conf"), bytes, 0o664);
        clean(&fs, &seed(b"seed\n"));
        assert_eq!(at(&fs), file(bytes, 0o664));
        clean(&fs, &Plan::new());
        assert_eq!(at(&fs), file(bytes, 0o664));
        // Not Gripsack's either when a copy comes instead.
        rollback(&fs, Some(1)).unwrap();
        drifts(&fs, &copy(b"managed\n"));
        converged(take_over(&fs, &copy(b"managed\n")).unwrap());
        clean(&fs, &Plan::new());
        assert_eq!(at(&fs), file(bytes, 0o664));
    }
}

// claim: DEP-66
#[test]
fn a_seed_that_was_deleted_is_written_again() {
    let fs = world();
    clean(&fs, &seed(b"one\n"));
    clean(&fs, &seed(b"two\n"));
    remove(&fs, &home(".conf"));
    // No generation, and yet the file is the one of now.
    converged(apply(&fs, &seed(b"two\n")).unwrap());
    assert_eq!(at(&fs), file(b"two\n", 0o644));
    clean(&fs, &Plan::new());
    assert_eq!(at(&fs), Found::Nothing);
}

// claim: DEP-66
#[test]
fn a_seed_takes_what_another_mode_left() {
    // A copy becomes the user's as it stands; a link becomes a file.
    let fs = world();
    write(&fs, &home(".conf"), b"mine\n", 0o600);
    converged(take_over(&fs, &copy(b"managed\n")).unwrap());
    let standing = at(&fs);
    clean(&fs, &seed(b"seed\n"));
    assert_eq!(at(&fs), standing);
    clean(&fs, &Plan::new().link(FILE, b"linked\n"));
    assert_eq!(at(&fs), stable(".conf"));
    clean(&fs, &seed(b"seed\n"));
    assert_eq!(at(&fs), file(b"seed\n", 0o644));
    // And the origin is still the file of before.
    clean(&fs, &Plan::new());
    assert_eq!(at(&fs), file(b"mine\n", 0o600));
}

// claim: DEP-67
#[test]
fn absence_takes_a_file_with_consent_and_gives_it_back() {
    let fs = world();
    write(&fs, &home(".conf"), b"mine\n", 0o4751);
    drifts(&fs, &absent());
    assert_eq!(at(&fs), file(b"mine\n", 0o4751));
    converged(take_over(&fs, &absent()).unwrap());
    assert_eq!(at(&fs), Found::Nothing);
    unchanged(&fs, &absent());
    clean(&fs, &Plan::new());
    assert_eq!(at(&fs), file(b"mine\n", 0o4751));
    // The rollback takes the same file away again without asking.
    let (_, report) = rollback(&fs, Some(1)).unwrap();
    assert!(report.left.is_empty(), "{report:?}");
    assert_eq!(at(&fs), Found::Nothing);
    rollback(&fs, Some(2)).unwrap();
    assert_eq!(at(&fs), file(b"mine\n", 0o4751));
}

// claim: DEP-67
#[test]
fn absence_removes_what_is_gripsacks_and_keeps_the_origin() {
    for plan in [copy(b"managed\n"), Plan::new().link(FILE, b"managed\n")] {
        let fs = world();
        write(&fs, &home(".conf"), b"mine\n", 0o640);
        converged(take_over(&fs, &plan).unwrap());
        clean(&fs, &absent());
        assert_eq!(at(&fs), Found::Nothing);
        clean(&fs, &plan);
        clean(&fs, &absent());
        clean(&fs, &Plan::new());
        assert_eq!(at(&fs), file(b"mine\n", 0o640));
    }
}

// claim: DEP-67
#[test]
fn a_file_that_comes_back_where_nothing_should_be_is_drift() {
    let fs = world();
    clean(&fs, &absent());
    assert_eq!(at(&fs), Found::Nothing);
    write(&fs, &home(".conf"), b"again\n", 0o644);
    drifts(&fs, &absent());
    assert_eq!(at(&fs), file(b"again\n", 0o644));
    converged(take_over(&fs, &absent()).unwrap());
    assert_eq!(at(&fs), Found::Nothing);
    assert!(kept(&fs, b"again\n"));
}

// claim: DEP-67
#[test]
fn absence_makes_no_directory() {
    let fs = world();
    clean(&fs, &Plan::new().absent("~/.made/deep/x"));
    assert_eq!(found(&fs, &home(".made")), Found::Nothing);
    clean(&fs, &Plan::new().copy("~/.made/deep/x", b"x\n", false));
    clean(&fs, &Plan::new().absent("~/.made/deep/x"));
    assert_eq!(found(&fs, &home(".made")), Found::Nothing);
}

// claim: DEP-68
#[test]
fn a_private_copy_is_never_readable_by_others() {
    let fs = world();
    clean(&fs, &secret(b"token\n"));
    assert_eq!(at(&fs), file(b"token\n", 0o600));
    // Opened by hand, it is drift and not a second opinion.
    write(&fs, &home(".conf"), b"token\n", 0o644);
    drifts(&fs, &secret(b"token\n"));
    converged(take_over(&fs, &secret(b"token\n")).unwrap());
    assert_eq!(at(&fs), file(b"token\n", 0o600));
    // Without the word it stays closed.
    clean(&fs, &copy(b"other\n"));
    assert_eq!(at(&fs), file(b"other\n", 0o600));
}

// claim: DEP-68
#[test]
fn a_private_copy_closes_what_was_open() {
    // The user's file with the same bytes is adopted and closed; its bits
    // come back with it.
    let fs = world();
    write(&fs, &home(".conf"), b"token\n", 0o644);
    clean(&fs, &secret(b"token\n"));
    assert_eq!(at(&fs), file(b"token\n", 0o600));
    clean(&fs, &Plan::new());
    assert_eq!(at(&fs), file(b"token\n", 0o644));
    // A copy that was not private.
    let fs = world();
    clean(&fs, &copy(b"token\n"));
    clean(&fs, &secret(b"token\n"));
    assert_eq!(at(&fs), file(b"token\n", 0o600));
    // And a seed, where nothing is.
    let fs = world();
    clean(&fs, &seed(b"token\n").private());
    assert_eq!(at(&fs), file(b"token\n", 0o600));
}

/// The mode of the only slot, by the generation `current` names.
fn mode_of(plan: &Plan) -> Mode {
    plan.planned().generation.slots.first().unwrap().mode
}

/// Stop the switch from `from` to `to` anywhere, over the user's `mine`:
/// recovery and a repeated apply end in one of the two, no byte of theirs is
/// lost, and undoing it gives the file back.
fn every_cut(kinds: CrashKinds, from: &Plan, to: &Plan, ends: [Found; 2]) {
    let initial = world();
    write(&initial, &home(".conf"), b"mine\n", 0o640);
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
                Some(1) => (from, &ends[0]),
                Some(2) => (to, &ends[1]),
                other => return Err(format!("settled in {other:?}")),
            };
            for path in tree(&image, "/home/u") {
                if path.contains("gripsack-kept-") {
                    remove(&image, &path);
                }
            }
            apply(&image, plan).map_err(|error| error.to_string())?;
            if at(&image) != *end {
                return Err(format!("{:?}: {:?}", mode_of(plan), at(&image)));
            }
            if at(&image) != file(b"mine\n", 0o640) && !kept(&image, b"mine\n") {
                return Err("the user's file is not in the store".to_owned());
            }
            apply(&image, &Plan::new()).map_err(|error| error.to_string())?;
            if at(&image) != file(b"mine\n", 0o640) {
                return Err(format!("undone: {:?}", at(&image)));
            }
            Ok(())
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.cuts > 20, "{explored:?}");
}

// claim: DEP-67
// claim: DEP-68
#[test]
fn every_mode_survives_every_cut() {
    let managed = || file(b"managed\n", 0o640);
    let copy = || copy(b"managed\n");
    for kinds in [CrashKinds::Kill, CrashKinds::PowerLoss] {
        every_cut(kinds, &copy(), &absent(), [managed(), Found::Nothing]);
        every_cut(
            kinds,
            &absent(),
            &copy(),
            [Found::Nothing, file(b"managed\n", 0o644)],
        );
        every_cut(
            kinds,
            &copy(),
            &secret(b"token\n"),
            [managed(), file(b"token\n", 0o600)],
        );
    }
}

// claim: DEP-66
#[test]
fn a_seed_survives_every_cut() {
    for kinds in [CrashKinds::Kill, CrashKinds::PowerLoss] {
        every_cut(
            kinds,
            &absent(),
            &seed(b"seed\n"),
            [Found::Nothing, file(b"seed\n", 0o644)],
        );
        every_cut(
            kinds,
            &seed(b"seed\n"),
            &absent(),
            [
                // Theirs was there: the seed never had it.
                file(b"mine\n", 0o640),
                Found::Nothing,
            ],
        );
    }
}
