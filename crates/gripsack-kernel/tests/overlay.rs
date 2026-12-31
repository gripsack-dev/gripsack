//! Spec: docs/spec/machines.md
//!
//! Unit tests for the Ring 0 overlay calculus (`#840`), host admission, and
//! workspace discovery (`#511`).

use gripsack_kernel::discover::{self, Choice, Kind, Scope};
use gripsack_kernel::env_admit::{self, HostCaps, HostNeeds, Missing};
use gripsack_kernel::overlay::{
    EntryKind, OverlayClaim, OverlayError, resolve_overlay, resolve_overlay_sorted,
};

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

#[test]
fn resolve_overlay_sorted_matches_unsorted_and_handles_large_inputs() {
    let mut claims = Vec::new();
    for i in 0u32..500 {
        claims.push(claim(&[i, 1], &[i, 1], 0, EntryKind::TreeLeaf, i * 2));
        if i % 3 == 0 {
            claims.push(claim(&[i, 1], &[i, 1], 1, EntryKind::TreeLeaf, i * 2 + 1));
        }
    }
    let mut reversed = claims.clone();
    reversed.reverse();
    let expected = resolve_overlay(&reversed).unwrap();
    let mut sorted = reversed.clone();
    sorted.sort_by(|a, b| a.case_key.cmp(&b.case_key));
    assert_eq!(resolve_overlay_sorted(&sorted).unwrap(), expected);
    assert_eq!(resolve_overlay_sorted(&reversed).unwrap(), expected);

    // Same-key hidden leaf error agrees between sorted and unsorted
    let bad = vec![
        claim(&[1], &[1], 0, EntryKind::FileRule { whole_dir: false }, 10),
        claim(&[1], &[1], 1, EntryKind::TreeLeaf, 20),
        claim(&[2], &[2], 0, EntryKind::Scalar, 30),
        claim(&[2], &[2], 0, EntryKind::Scalar, 31),
    ];
    assert_eq!(resolve_overlay_sorted(&bad), resolve_overlay(&bad));
}

#[test]
fn retention_plan_sorted_matches_unsorted() {
    use gripsack_kernel::retention::{self, Inventory, Pins};
    use gripsack_kernel::{Digest, GenerationId, GenerationList};

    let digest_of = |n: u32| {
        let mut bytes = [0u8; 32];
        bytes[28..32].copy_from_slice(&n.to_be_bytes());
        Digest::from_bytes(bytes)
    };
    let objects: Vec<Digest> = (0u32..400).map(digest_of).collect();
    let mut roots_sorted: Vec<Digest> = (0u32..100).step_by(2).map(digest_of).collect();
    let mut entries_sorted: Vec<Digest> = (50u32..250).step_by(3).map(digest_of).collect();
    let mut displaced_sorted: Vec<Digest> = (200u32..350).step_by(5).map(digest_of).collect();
    assert!(retention::is_sorted_digests(&roots_sorted));
    assert!(retention::is_sorted_digests(&entries_sorted));
    assert!(retention::is_sorted_digests(&displaced_sorted));

    let gens = GenerationList::new(vec![GenerationId::new(1), GenerationId::new(2)]).unwrap();
    let sorted_inv = Inventory {
        generations: gens.clone(),
        current: Some(GenerationId::new(2)),
        pending: None,
        manifests: vec![Pins {
            generation: GenerationId::new(2),
            entries: entries_sorted.clone(),
            displaced: displaced_sorted.clone(),
        }],
        roots: roots_sorted.clone(),
        objects: objects.clone(),
    };
    roots_sorted.reverse();
    entries_sorted.reverse();
    displaced_sorted.reverse();
    let unsorted_inv = Inventory {
        generations: gens,
        current: Some(GenerationId::new(2)),
        pending: None,
        manifests: vec![Pins {
            generation: GenerationId::new(2),
            entries: entries_sorted,
            displaced: displaced_sorted,
        }],
        roots: roots_sorted,
        objects,
    };
    let p_sorted = retention::plan(&sorted_inv, 1);
    let p_unsorted = retention::plan(&unsorted_inv, 1);
    assert_eq!(p_sorted.prune, p_unsorted.prune);
    assert_eq!(p_sorted.delete, p_unsorted.delete);
}

#[test]
fn deploy_worklist_and_converge_turns_handle_large_sorted_manifests() {
    use gripsack_kernel::converge;
    use gripsack_kernel::deploy::{Entry, Manifest, Mode, Slot, worklist};
    use gripsack_kernel::{DestId, Digest};

    let entry = |n: u32| Entry {
        mode: Mode::Link,
        object: Digest::from_bytes([u8::try_from(n % 251).unwrap(); 32]),
        exec: false,
        private: false,
        admitting: false,
        displaced: None,
    };
    let from_slots: Vec<Slot> = (0u32..600)
        .step_by(2)
        .map(|i| Slot {
            dest: DestId::new(i),
            entry: entry(i),
        })
        .collect();
    let to_slots: Vec<Slot> = (0u32..600)
        .step_by(3)
        .map(|i| Slot {
            dest: DestId::new(i),
            entry: entry(i + 1),
        })
        .collect();
    let from = Manifest::new(from_slots, Digest::from_bytes([1; 32])).unwrap();
    let to = Manifest::new(to_slots, Digest::from_bytes([2; 32])).unwrap();

    let list = worklist(&from, &to);
    let turns = converge::turns(&from, &to);
    assert_eq!(turns.len(), list.len());
    for (dest, turn) in list.iter().zip(turns.iter()) {
        assert_eq!(turn.dest, *dest);
        assert_eq!(turn.from.as_ref(), from.entry(*dest));
        assert_eq!(turn.to.as_ref(), to.entry(*dest));
    }
}

#[test]
fn a_mask_clears_what_is_before_it_at_or_below_its_path() {
    use gripsack_kernel::overlay::{Mask, resolve_layers};
    let leaf = |path: &[u32], layer: u32, payload: u32| {
        claim(path, path, layer, EntryKind::TreeLeaf, payload)
    };
    let claims = [
        leaf(&[1], 0, 1),
        leaf(&[2, 1], 0, 2),
        leaf(&[2, 2], 0, 3),
        leaf(&[2, 2], 1, 4),
        leaf(&[2, 3], 2, 5),
    ];
    let mask = |path: &[u32], layer| Mask {
        case_key: path.to_vec(),
        layer,
    };
    let left = |masks: &[Mask]| -> Vec<u32> {
        let Ok(won) = resolve_layers(&claims, masks) else {
            panic!("no clash");
        };
        won.iter().map(|entry| entry.payload).collect()
    };
    assert_eq!(left(&[]), [1, 2, 4, 5]);
    // The mask's own layer and later ones stand.
    assert_eq!(left(&[mask(&[2], 1)]), [1, 4, 5]);
    assert_eq!(left(&[mask(&[2], 2)]), [1, 5]);
    // Not a component's prefix, and not what lies above.
    assert_eq!(left(&[mask(&[2, 1, 1], 9), mask(&[3], 9)]), [1, 2, 4, 5]);
}
