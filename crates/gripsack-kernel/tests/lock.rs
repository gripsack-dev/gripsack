//! Spec: docs/spec/lock.md
//!
//! The plan table of lock.md, row by row and column by column. What holds
//! for every input is a theorem (proofs/Kernel/Lock.lean); this is the table
//! itself, so a reader can check the function against the spec.
use gripsack_kernel::lock::{Action, NameId, Request, SpecDigest, plan, settled, unknown};

/// The four rows of the table, as one tool each.
const NEW: NameId = 1; // declared, not in the lock
const CHANGED: NameId = 2; // declared, in the lock, spec differs
const SAME: NameId = 3; // declared, in the lock, spec equal
const GONE: NameId = 4; // in the lock, not declared

const DECLARED: [(NameId, SpecDigest); 3] = [(NEW, 10), (CHANGED, 20), (SAME, 30)];
const LOCKED: [(NameId, SpecDigest); 3] = [(CHANGED, 21), (SAME, 30), (GONE, 40)];

fn word(action: &Action) -> &'static str {
    match action {
        Action::Keep => "Keep",
        Action::Resolve => "Resolve",
        Action::Move => "Move",
        Action::Drop => "Drop",
    }
}

fn planned(request: &Request) -> Vec<(NameId, &'static str)> {
    plan(&DECLARED, &LOCKED, request)
        .iter()
        .map(|(name, action)| (*name, word(action)))
        .collect()
}

// claim: LOCK-1
// claim: LOCK-2
#[test]
fn the_plan_is_the_table_of_the_spec() {
    // | Tool is                             | Complete | UpdateAll | Update(names)            |
    // | Declared, not in the lock           | Resolve  | Resolve   | Resolve                  |
    // | Declared, in the lock, spec differs | Resolve  | Resolve   | Resolve                  |
    // | Declared, in the lock, spec equal   | Keep     | Move      | Move if named, else Keep |
    // | In the lock, not declared           | Drop     | Drop      | Drop                     |
    let table = [
        (Request::Complete, ["Resolve", "Resolve", "Keep", "Drop"]),
        (Request::UpdateAll, ["Resolve", "Resolve", "Move", "Drop"]),
        (
            Request::Update(vec![SAME]),
            ["Resolve", "Resolve", "Move", "Drop"],
        ),
        (
            Request::Update(vec![NEW, CHANGED]),
            ["Resolve", "Resolve", "Keep", "Drop"],
        ),
        (
            Request::Update(vec![]),
            ["Resolve", "Resolve", "Keep", "Drop"],
        ),
    ];
    for (request, [new, changed, same, gone]) in table {
        assert_eq!(
            planned(&request),
            [(NEW, new), (CHANGED, changed), (SAME, same), (GONE, gone)]
        );
    }
}

// claim: LOCK-1
#[test]
fn every_name_has_one_action_whatever_the_two_lists_hold() {
    // Every pair of subsets of four tools, each tool locked with the
    // declared spec or with another.
    let names: [NameId; 4] = [1, 2, 3, 4];
    for declared_mask in 0u32..16 {
        for locked_mask in 0u32..16 {
            for changed_mask in 0u32..16 {
                let on = |mask: u32, name: NameId| mask & (1 << (name - 1)) != 0;
                let declared: Vec<(NameId, SpecDigest)> = names
                    .iter()
                    .filter(|name| on(declared_mask, **name))
                    .map(|name| (*name, 7))
                    .collect();
                let locked: Vec<(NameId, SpecDigest)> = names
                    .iter()
                    .filter(|name| on(locked_mask, **name))
                    .map(|name| (*name, if on(changed_mask, *name) { 8 } else { 7 }))
                    .collect();
                for request in [
                    Request::Complete,
                    Request::UpdateAll,
                    Request::Update(vec![2, 4]),
                ] {
                    let moved = |name: NameId| match &request {
                        Request::Complete => false,
                        Request::UpdateAll => true,
                        Request::Update(named) => named.contains(&name),
                    };
                    let mut got: Vec<(NameId, &str)> = plan(&declared, &locked, &request)
                        .iter()
                        .map(|(name, action)| (*name, word(action)))
                        .collect();
                    got.sort_unstable();
                    let want: Vec<(NameId, &str)> = names
                        .iter()
                        .filter(|name| on(declared_mask | locked_mask, **name))
                        .map(|name| {
                            let action = match (on(declared_mask, *name), on(locked_mask, *name)) {
                                (true, false) => "Resolve",
                                (true, true) if on(changed_mask, *name) => "Resolve",
                                (true, true) if moved(*name) => "Move",
                                (true, true) => "Keep",
                                (false, _) => "Drop",
                            };
                            (*name, action)
                        })
                        .collect();
                    assert_eq!(got, want, "{declared:?} {locked:?}");
                }
            }
        }
    }
}

// claim: LOCK-3
#[test]
fn settled_is_a_lock_that_answers_the_file() {
    let same = [(1, 10), (2, 20)];
    assert!(settled(&plan(&same, &same, &Request::Complete)));
    // In another order: the plan joins by name.
    assert!(settled(&plan(
        &same,
        &[(2, 20), (1, 10)],
        &Request::Complete
    )));
    assert!(settled(&plan(&[], &[], &Request::Complete)));
    for (declared, locked) in [
        // Missing, changed, extra.
        (&same[..], &[(1, 10)][..]),
        (&same[..], &[(1, 10), (2, 21)][..]),
        (&same[..], &[(1, 10), (2, 20), (3, 30)][..]),
        (&[][..], &[(3, 30)][..]),
    ] {
        assert!(!settled(&plan(declared, locked, &Request::Complete)));
    }
    // An update is never settled while a tool is locked.
    assert!(!settled(&plan(&same, &same, &Request::UpdateAll)));
    assert!(!settled(&plan(&same, &same, &Request::Update(vec![2]))));
    assert!(settled(&plan(&same, &same, &Request::Update(vec![]))));
}

#[test]
fn an_update_names_only_declared_tools() {
    let declared = [(1, 10), (2, 20)];
    assert!(unknown(&declared, &Request::Complete).is_empty());
    assert!(unknown(&declared, &Request::UpdateAll).is_empty());
    assert!(unknown(&declared, &Request::Update(vec![2, 1])).is_empty());
    assert_eq!(unknown(&declared, &Request::Update(vec![9, 2, 5])), [9, 5]);
}
