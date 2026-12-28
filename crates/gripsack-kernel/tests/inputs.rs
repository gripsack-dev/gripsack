//! Spec: docs/spec/deploy.md
//!
//! Unit tests for `gripsack_kernel::inputs` (`HOOK-3`, `HOOK-5`..`HOOK-8`).
use gripsack_kernel::inputs::{
    AtomDiff, AtomDigest, DiffOp, DueReason, HookDisposition, HookRecord, InputKind, canonicalize,
    decide_due, diff_atoms, schedule_hooks, select_paths,
};

fn p(parts: &[&str]) -> Vec<Vec<u8>> {
    parts.iter().map(|s| s.as_bytes().to_vec()).collect()
}

fn atom(kind: InputKind, key: &str, fill: u8) -> AtomDigest {
    AtomDigest {
        kind,
        key: key.as_bytes().to_vec(),
        digest: [fill; 32],
    }
}

// claim: HOOK-3
#[test]
fn select_paths_is_ascending_deduped_and_order_independent() {
    let candidates = vec![
        p(&["a", "one.json"]),
        p(&["a", "two.toml"]),
        p(&["b", "sub", "three.json"]),
        p(&["c"]),
    ];
    let p1 = vec![p(&["a", "*.json"]), p(&["**", "*.json"])];
    let p2 = vec![
        p(&["**", "*.json"]),
        p(&["a", "*.json"]),
        p(&["a", "*.json"]),
    ];
    let got1 = select_paths(&p1, &candidates);
    let got2 = select_paths(&p2, &candidates);
    assert_eq!(got1, vec![0, 2]);
    assert_eq!(got1, got2);
}

// claim: HOOK-5
#[test]
fn canonicalize_sorts_dedups_and_is_idempotent() {
    let raw = vec![
        atom(InputKind::Variable, "Z", 1),
        atom(InputKind::Destination, "a", 2),
        atom(InputKind::Variable, "A", 3),
        atom(InputKind::Destination, "a", 2),
        atom(InputKind::Script, "", 4),
    ];
    let canon = canonicalize(&raw);
    assert_eq!(
        canon,
        vec![
            atom(InputKind::Script, "", 4),
            atom(InputKind::Destination, "a", 2),
            atom(InputKind::Variable, "A", 3),
            atom(InputKind::Variable, "Z", 1),
        ]
    );
    assert_eq!(canonicalize(&canon), canon);
}

// claim: HOOK-6
#[test]
fn diff_atoms_reports_added_removed_modified_and_empty_iff_equal() {
    let a = canonicalize(&[
        atom(InputKind::Script, "", 1),
        atom(InputKind::Destination, "~/.bashrc", 2),
        atom(InputKind::Variable, "OLD", 3),
    ]);
    let b = canonicalize(&[
        atom(InputKind::Script, "", 1),
        atom(InputKind::Destination, "~/.bashrc", 9),
        atom(InputKind::Variable, "NEW", 4),
    ]);
    assert!(diff_atoms(&a, &a).is_empty());
    let diffs = diff_atoms(&a, &b);
    assert_eq!(
        diffs,
        vec![
            AtomDiff {
                kind: InputKind::Destination,
                key: b"~/.bashrc".to_vec(),
                op: DiffOp::Modified,
            },
            AtomDiff {
                kind: InputKind::Variable,
                key: b"NEW".to_vec(),
                op: DiffOp::Added,
            },
            AtomDiff {
                kind: InputKind::Variable,
                key: b"OLD".to_vec(),
                op: DiffOp::Removed,
            },
        ]
    );
}

// claim: HOOK-7
#[test]
fn schedule_hooks_orders_dag_lexicographically_and_rejects_cycles() {
    assert_eq!(schedule_hooks(3, &[]), Ok(vec![0, 1, 2]));
    // 2 -> 0, 1 -> 0: ready initially are 1 and 2; min tie-break runs 1, then 2, then 0.
    assert_eq!(schedule_hooks(3, &[(2, 0), (1, 0)]), Ok(vec![1, 2, 0]));
    // Cycle 0 -> 1 -> 0 with independent 2.
    assert_eq!(schedule_hooks(3, &[(0, 1), (1, 0)]), Err(vec![0, 1]));
    // Self-loop.
    assert_eq!(schedule_hooks(2, &[(1, 1)]), Err(vec![1]));
    // Out-of-range edge.
    assert!(schedule_hooks(2, &[(0, 5)]).is_err());
}

// claim: HOOK-8
#[test]
fn decide_due_blocks_failed_predecessor_even_on_repair() {
    let rec = HookRecord {
        digest: [1; 32],
        atoms: vec![atom(InputKind::Script, "", 1)],
    };
    let target = HookRecord {
        digest: [2; 32],
        atoms: vec![atom(InputKind::Script, "", 2)],
    };
    assert_eq!(
        decide_due(Some(&rec), &target, true, &[0, 2], &[2]),
        HookDisposition::Blocked {
            failed_predecessor: 2
        }
    );
    assert_eq!(
        decide_due(Some(&rec), &rec, true, &[0], &[]),
        HookDisposition::Due(DueReason::Repair)
    );
    assert_eq!(
        decide_due(None, &target, false, &[], &[]),
        HookDisposition::Due(DueReason::Unrecorded)
    );
    assert_eq!(
        decide_due(Some(&rec), &rec, false, &[], &[]),
        HookDisposition::UpToDate
    );
    assert_eq!(
        decide_due(Some(&rec), &target, false, &[], &[]),
        HookDisposition::Due(DueReason::Changed(vec![AtomDiff {
            kind: InputKind::Script,
            key: Vec::new(),
            op: DiffOp::Modified,
        }]))
    );
}
