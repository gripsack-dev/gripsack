//! Spec: docs/spec/machines.md
//!
//! Unit tests for the Ring 0 overlay calculus (`#840`), host admission, and
//! workspace discovery (`#511`).

use gripsack_kernel::discover::{self, Choice, Kind, Scope};
use gripsack_kernel::env_admit::{self, HostCaps, HostNeeds, Missing};
use gripsack_kernel::overlay::{EntryKind, OverlayClaim, OverlayError, resolve_overlay};

fn claim(
    path: &[u32],
    case_key: &[u32],
    layer: u32,
    kind: EntryKind,
    payload: u32,
) -> OverlayClaim {
    OverlayClaim {
        path: path.to_vec(),
        case_key: case_key.to_vec(),
        layer,
        kind,
        payload,
    }
}

#[test]
fn overlay_latest_layer_wins_and_is_order_independent() {
    let a = [
        claim(&[1], &[1], 0, EntryKind::Scalar, 10),
        claim(&[2], &[2], 0, EntryKind::Scalar, 20),
        claim(&[1], &[1], 2, EntryKind::Scalar, 12),
        claim(&[1], &[1], 1, EntryKind::Scalar, 11),
    ];
    let b = [a[3].clone(), a[1].clone(), a[2].clone(), a[0].clone()];
    let out_a = resolve_overlay(&a).unwrap();
    let out_b = resolve_overlay(&b).unwrap();
    assert_eq!(out_a, out_b);
    assert_eq!(out_a.len(), 2);
    assert_eq!(out_a[0].case_key, [1]);
    assert_eq!(out_a[0].layer, 2);
    assert_eq!(out_a[0].payload, 12);
    assert_eq!(out_a[1].case_key, [2]);
    assert_eq!(out_a[1].layer, 0);
    assert_eq!(out_a[1].payload, 20);
}

#[test]
fn overlay_refuses_same_layer_case_fold_prefix_and_hidden_leaf() {
    // Same-layer scalar clash
    assert_eq!(
        resolve_overlay(&[
            claim(&[1], &[1], 0, EntryKind::Scalar, 1),
            claim(&[1], &[1], 0, EntryKind::Scalar, 2),
        ]),
        Err(OverlayError::PathClash {
            first: 1,
            second: 2
        })
    );
    // Case-folding clash across layers (different path, same case_key)
    assert_eq!(
        resolve_overlay(&[
            claim(&[1, 2], &[1, 9], 0, EntryKind::TreeLeaf, 1),
            claim(&[1, 3], &[1, 9], 1, EntryKind::TreeLeaf, 2),
        ]),
        Err(OverlayError::PathClash {
            first: 1,
            second: 2
        })
    );
    // Strict prefix containment (length diff > 1)
    assert_eq!(
        resolve_overlay(&[
            claim(&[1], &[1], 0, EntryKind::Part, 1),
            claim(&[1, 2, 3], &[1, 2, 3], 0, EntryKind::Part, 2),
        ]),
        Err(OverlayError::PathClash {
            first: 1,
            second: 2
        })
    );
    // Whole-dir FileRule shadows descendant TreeLeaf
    assert_eq!(
        resolve_overlay(&[
            claim(
                &[1, 2],
                &[1, 2],
                0,
                EntryKind::FileRule { whole_dir: true },
                10
            ),
            claim(&[1, 2, 3], &[1, 2, 3], 1, EntryKind::TreeLeaf, 20),
        ]),
        Err(OverlayError::HiddenLeaf { leaf: 20, rule: 10 })
    );
    // Later FileRule overrides earlier TreeLeaf; same/later TreeLeaf is hidden
    let ok = resolve_overlay(&[
        claim(&[1], &[1], 0, EntryKind::TreeLeaf, 1),
        claim(&[1], &[1], 1, EntryKind::FileRule { whole_dir: false }, 2),
    ])
    .unwrap();
    assert_eq!(ok.len(), 1);
    assert_eq!(ok[0].payload, 2);

    assert_eq!(
        resolve_overlay(&[
            claim(&[1], &[1], 0, EntryKind::FileRule { whole_dir: false }, 1),
            claim(&[1], &[1], 1, EntryKind::TreeLeaf, 2),
        ]),
        Err(OverlayError::HiddenLeaf { leaf: 2, rule: 1 })
    );
}

#[test]
fn env_admit_checks_glibc_and_libraries() {
    let needs = HostNeeds {
        glibc: Some(vec![2, 38]),
        libraries: vec![1, 2],
    };
    assert_eq!(
        env_admit::admits(
            &needs,
            &HostCaps {
                glibc: Some(vec![2, 39]),
                libraries: vec![2, 1, 3],
            }
        ),
        Ok(())
    );
    assert_eq!(
        env_admit::admits(
            &needs,
            &HostCaps {
                glibc: Some(vec![2, 9]),
                libraries: vec![1, 2],
            }
        ),
        Err(Missing::GlibcTooOld)
    );
    assert_eq!(
        env_admit::admits(
            &needs,
            &HostCaps {
                glibc: None,
                libraries: vec![1, 2],
            }
        ),
        Err(Missing::GlibcUnknown)
    );
    assert_eq!(
        env_admit::admits(
            &needs,
            &HostCaps {
                glibc: Some(vec![2, 38]),
                libraries: vec![1],
            }
        ),
        Err(Missing::Libraries(vec![2]))
    );
}

#[test]
fn discover_respects_scopes() {
    assert_eq!(
        discover::choose(Scope::Home, &[true, true], true, None),
        Choice::Home
    );
    assert_eq!(
        discover::choose(Scope::Home, &[true], false, None),
        Choice::Nothing
    );
    assert_eq!(
        discover::choose(Scope::HomeOrProject, &[true], true, None),
        Choice::Home
    );
    assert_eq!(
        discover::choose(Scope::HomeOrProject, &[false, true], false, None),
        Choice::Ancestor(1, Kind::Project)
    );
    assert_eq!(
        discover::choose(Scope::ProjectOrHome, &[false, true, true], true, Some(1)),
        Choice::Ancestor(1, Kind::Home)
    );
}
