//! Spec: docs/spec/lock.md
//!
//! The plan table of lock.md, row by row and column by column. What holds
//! for every input is a theorem (proofs/Kernel/Lock.lean); this is the table
//! itself, so a reader can check the function against the spec.
use gripsack_kernel::lock::{
    Action, Key, NameId, PlatformId, Request, SpecDigest, plan, settled, unknown,
};

const HERE: PlatformId = 0;
const ELSEWHERE: PlatformId = 1;

fn pins(platform: PlatformId, pairs: &[(NameId, SpecDigest)]) -> Vec<Key> {
    pairs
        .iter()
        .map(|&(name, spec)| Key {
            platform,
            name,
            spec,
        })
        .collect()
}

/// A plan as rows of platform, name, spec and the word of the action.
type Row = (PlatformId, NameId, SpecDigest, &'static str);

fn rows(declared: &[(NameId, SpecDigest)], locked: &[Key], request: &Request) -> Vec<Row> {
    plan(HERE, declared, locked, request)
        .iter()
        .map(|(key, action)| (key.platform, key.name, key.spec, word(action)))
        .collect()
}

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

// claim: LOCK-1
// claim: LOCK-2
#[test]
fn the_plan_is_the_table_of_the_spec() {
    // | Pin is                                      | Complete | UpdateAll | Update(names)            |
    // | Declared, not in the lock                   | Resolve  | Resolve   | Resolve                  |
    // | Declared, in the lock with the same spec    | Keep     | Move      | Move if named, else Keep |
    // | In the lock, not declared with that spec    | Drop     | Drop      | Drop                     |
    // A changed declaration is the first row for its new spec and the last
    // for the old one.
    let table = [
        (Request::Complete, "Keep"),
        (Request::UpdateAll, "Move"),
        (Request::Update(vec![SAME]), "Move"),
        (Request::Update(vec![NEW, CHANGED]), "Keep"),
        (Request::Update(vec![]), "Keep"),
    ];
    for (request, same) in table {
        assert_eq!(
            rows(&DECLARED, &pins(HERE, &LOCKED), &request),
            [
                (HERE, NEW, 10, "Resolve"),
                (HERE, CHANGED, 20, "Resolve"),
                (HERE, SAME, 30, same),
                (HERE, CHANGED, 21, "Drop"),
                (HERE, GONE, 40, "Drop"),
            ]
        );
    }
}

// claim: LOCK-25
#[test]
fn another_platforms_pin_stays_while_its_tool_is_declared() {
    let mut locked = pins(HERE, &[(SAME, 30)]);
    locked.extend(pins(ELSEWHERE, &[(SAME, 30), (CHANGED, 21), (NEW, 10)]));
    for (request, same) in [
        (Request::Complete, "Keep"),
        (Request::UpdateAll, "Move"),
        (Request::Update(vec![SAME, NEW]), "Move"),
    ] {
        assert_eq!(
            rows(&DECLARED, &locked, &request),
            [
                (HERE, NEW, 10, "Resolve"),
                (HERE, CHANGED, 20, "Resolve"),
                (HERE, SAME, 30, same),
                (ELSEWHERE, SAME, 30, "Keep"),
                (ELSEWHERE, CHANGED, 21, "Drop"),
                (ELSEWHERE, NEW, 10, "Keep"),
            ]
        );
    }
}

// claim: LOCK-1
#[test]
fn every_pin_has_one_action_whatever_the_two_lists_hold() {
    // Every subset of two names with two specs declared, and every subset of
    // the same pairs on two platforms locked.
    let pairs: [(NameId, SpecDigest); 4] = [(1, 7), (1, 8), (2, 7), (2, 8)];
    let on = |mask: u32, bit: usize| mask & (1 << bit) != 0;
    for declared_mask in 0u32..16 {
        let declared: Vec<(NameId, SpecDigest)> = (0..4)
            .filter(|&bit| on(declared_mask, bit))
            .map(|bit| pairs[bit])
            .collect();
        for locked_mask in 0u32..256 {
            let locked: Vec<Key> = (0..8)
                .filter(|&bit| on(locked_mask, bit))
                .map(|bit| Key {
                    platform: (bit / 4) as PlatformId,
                    name: pairs[bit % 4].0,
                    spec: pairs[bit % 4].1,
                })
                .collect();
            for request in [
                Request::Complete,
                Request::UpdateAll,
                Request::Update(vec![2]),
            ] {
                let moved = |name: NameId| match &request {
                    Request::Complete => false,
                    Request::UpdateAll => true,
                    Request::Update(named) => named.contains(&name),
                };
                let mut want: Vec<Row> = Vec::new();
                for platform in [HERE, ELSEWHERE] {
                    for (bit, &(name, spec)) in pairs.iter().enumerate() {
                        let locked = on(locked_mask, platform as usize * 4 + bit);
                        let action = match (on(declared_mask, bit), locked, platform == HERE) {
                            (true, false, true) => "Resolve",
                            (true, true, true) if moved(name) => "Move",
                            (true, true, _) => "Keep",
                            (false, true, _) => "Drop",
                            (_, false, _) => continue,
                        };
                        want.push((platform, name, spec, action));
                    }
                }
                let mut got = rows(&declared, &locked, &request);
                got.sort_unstable();
                want.sort_unstable();
                assert_eq!(got, want, "{declared:?} {locked_mask:b}");
            }
        }
    }
}

// claim: LOCK-3
#[test]
fn settled_is_a_lock_that_answers_the_file() {
    let same = [(1, 10), (2, 20)];
    let settles = |declared: &[(NameId, SpecDigest)], locked: &[Key], request: &Request| {
        settled(&plan(HERE, declared, locked, request))
    };
    let complete = Request::Complete;
    assert!(settles(&same, &pins(HERE, &same), &complete));
    // In another order: the plan joins by key.
    assert!(settles(&same, &pins(HERE, &[(2, 20), (1, 10)]), &complete));
    assert!(settles(&[], &[], &complete));
    // Two pins of one name, and another platform's.
    let two = [(1, 10), (1, 11)];
    assert!(settles(&two, &pins(HERE, &two), &complete));
    let mut both = pins(HERE, &same);
    both.extend(pins(ELSEWHERE, &[(1, 10)]));
    assert!(settles(&same, &both, &complete));
    for (declared, locked) in [
        // Missing, changed, extra, and only for another platform.
        (&same[..], pins(HERE, &[(1, 10)])),
        (&same[..], pins(HERE, &[(1, 10), (2, 21)])),
        (&same[..], pins(HERE, &[(1, 10), (2, 20), (3, 30)])),
        (&[][..], pins(HERE, &[(3, 30)])),
        (&same[..], pins(ELSEWHERE, &same)),
    ] {
        assert!(!settles(declared, &locked, &complete));
    }
    // An update is never settled while a tool is locked.
    let locked = pins(HERE, &same);
    assert!(!settles(&same, &locked, &Request::UpdateAll));
    assert!(!settles(&same, &locked, &Request::Update(vec![2])));
    assert!(settles(&same, &locked, &Request::Update(vec![])));
}

#[test]
fn an_update_names_only_declared_tools() {
    let declared = [(1, 10), (2, 20)];
    assert!(unknown(&declared, &Request::Complete).is_empty());
    assert!(unknown(&declared, &Request::UpdateAll).is_empty());
    assert!(unknown(&declared, &Request::Update(vec![2, 1])).is_empty());
    assert_eq!(unknown(&declared, &Request::Update(vec![9, 2, 5])), [9, 5]);
}
