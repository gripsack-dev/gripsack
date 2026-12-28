//! Spec: docs/spec/store.md
//!
//! Unit tests for `gripsack_kernel::fs_plan` (`FSP-1`, `FSP-2`, `FSP-3`) and
//! `gripsack_kernel::repair::classify` (`STORE-15`, `STORE-22`).

use gripsack_kernel::Digest;
use gripsack_kernel::fs_plan::{
    CaptureTurn, Op, WellFormedError, capture_turn_plan, check_barriers, conda_prefix_plan,
    publish_beside_plan, publish_cross_dir_plan, repair_exchange_plan, sweep_retire_plan,
};
use gripsack_kernel::repair::{ExchangeRefusal, RepairDisposition, RepairFacts, classify};

#[test]
fn canonical_plans_pass_check_barriers() {
    let beside = publish_beside_plan(0, 1, 0, 1, true);
    assert_eq!(check_barriers(&beside, &[0]), Ok(()));

    let cross = publish_cross_dir_plan(0, 1, 0, 2, 1);
    assert_eq!(check_barriers(&cross, &[2]), Ok(()));

    let prefix = conda_prefix_plan(0, 1, 0, 2, 1, &[3, 4]);
    assert_eq!(check_barriers(&prefix, &[2]), Ok(()));

    let repair = repair_exchange_plan(0, 1, 0, 1);
    assert_eq!(check_barriers(&repair, &[0]), Ok(()));

    let sweep = sweep_retire_plan(0, 1, 0, 2, 1, true);
    assert_eq!(check_barriers(&sweep, &[0]), Ok(()));

    let capture = capture_turn_plan(&CaptureTurn {
        captures_dir: 0,
        home_dir: 1,
        intent_name: 0,
        intent_content: 0,
        live_name: 1,
        aside_name: 2,
        retained_name: 3,
        retained_content: 1,
    });
    assert_eq!(check_barriers(&capture, &[0]), Ok(()));
}

#[test]
fn unsynced_publish_is_rejected() {
    let ops = [
        Op::WriteTemp {
            dir: 1,
            name: 0,
            content: 0,
            mode: 0o600,
        },
        Op::RenameNoReplace {
            src_dir: 1,
            src_name: 0,
            dst_dir: 2,
            dst_name: 0,
        },
    ];
    assert_eq!(
        check_barriers(&ops, &[2]),
        Err(WellFormedError::UnsyncedPublish { op_index: 1 })
    );
}

#[test]
fn cross_parent_readonly_move_is_rejected() {
    let ops = [
        Op::CreateDir {
            parent: 0,
            name: 0,
            dst_slot: 1,
            mode: 0o700,
        },
        Op::SetDirMode {
            dir: 1,
            mode: 0o555,
        },
        Op::SyncDir { dir: 1 },
        Op::RenameNoReplace {
            src_dir: 0,
            src_name: 0,
            dst_dir: 2,
            dst_name: 0,
        },
    ];
    assert_eq!(
        check_barriers(&ops, &[2]),
        Err(WellFormedError::CrossParentReadOnlyMove { op_index: 3 })
    );
}

#[test]
fn unprotected_delete_is_rejected() {
    // Deleting inside a published root is forbidden.
    let in_pub = [Op::RemoveTree { dir: 0, name: 0 }];
    assert_eq!(
        check_barriers(&in_pub, &[0]),
        Err(WellFormedError::UnprotectedDelete { op_index: 0 })
    );

    // Deleting in staging before syncing the published root is forbidden.
    let unsynced_root = [
        Op::RenameNoReplace {
            src_dir: 0,
            src_name: 0,
            dst_dir: 1,
            dst_name: 0,
        },
        Op::SyncDir { dir: 1 },
        Op::RemoveTree { dir: 1, name: 0 },
    ];
    assert_eq!(
        check_barriers(&unsynced_root, &[0]),
        Err(WellFormedError::UnprotectedDelete { op_index: 2 })
    );
}

#[test]
fn repair_classify_protects_theirs_leased_and_deployed() {
    let d1 = Digest::from_bytes([1; 32]);
    let d2 = Digest::from_bytes([2; 32]);

    // Private displaced original always wins.
    assert_eq!(
        classify(&RepairFacts {
            is_private: true,
            is_theirs: true,
            is_leased: true,
            is_deployed: true,
            expected: d1,
            candidate: Some(d1),
        }),
        RepairDisposition::KeepTheirs
    );

    // Held live process root defers retirement even when not deployed.
    assert_eq!(
        classify(&RepairFacts {
            is_private: false,
            is_theirs: false,
            is_leased: true,
            is_deployed: false,
            expected: d1,
            candidate: None,
        }),
        RepairDisposition::DeferHeldRoot
    );

    // Deployed with matching candidate -> ExchangeVerified.
    assert_eq!(
        classify(&RepairFacts {
            is_private: false,
            is_theirs: false,
            is_leased: false,
            is_deployed: true,
            expected: d1,
            candidate: Some(d1),
        }),
        RepairDisposition::ExchangeVerified
    );

    // Deployed with wrong or missing candidate -> CannotExchange.
    assert_eq!(
        classify(&RepairFacts {
            is_private: false,
            is_theirs: false,
            is_leased: false,
            is_deployed: true,
            expected: d1,
            candidate: Some(d2),
        }),
        RepairDisposition::CannotExchange(ExchangeRefusal::WrongTree)
    );
    assert_eq!(
        classify(&RepairFacts {
            is_private: false,
            is_theirs: false,
            is_leased: false,
            is_deployed: true,
            expected: d1,
            candidate: None,
        }),
        RepairDisposition::CannotExchange(ExchangeRefusal::Unavailable)
    );

    // Unprotected corrupt object -> Retire.
    assert_eq!(
        classify(&RepairFacts {
            is_private: false,
            is_theirs: false,
            is_leased: false,
            is_deployed: false,
            expected: d1,
            candidate: None,
        }),
        RepairDisposition::Retire
    );
}
