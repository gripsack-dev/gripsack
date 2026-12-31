//! Spec: docs/spec/deploy.md
//!
//! `deploy::decide` against the decision table of deploy.md, written out row
//! by row, on every combination of a small universe: two objects, the five
//! modes, both private bits, the origin, the take-over, and permission bits that
//! agree and differ inside one identity. The permission arithmetic is checked
//! against the usual masks on all twelve bits.
use gripsack_kernel::Digest;
use gripsack_kernel::deploy::{
    Action, Entry, Held, Kept, Live, Mode, bits, carry, decide, evicted, executable, keeps, known,
    landing, private, written,
};

fn object(n: u8) -> Digest {
    Digest::from_bytes([n; 32])
}

const PERMS: [u16; 5] = [0o644, 0o664, 0o600, 0o755, 0o700];

fn kepts() -> Vec<Option<Kept>> {
    let mut all = vec![None];
    for n in [1, 2] {
        for perm in [0o644, 0o664, 0o600] {
            all.push(Some(Kept {
                object: object(n),
                perm,
            }));
        }
    }
    all
}

fn entries() -> Vec<Option<Entry>> {
    let mut all = vec![None];
    for mode in [
        Mode::Link,
        Mode::Copy,
        Mode::Block,
        Mode::Patch,
        Mode::Seed,
        Mode::Absent,
    ] {
        for n in [1, 2] {
            for private in [false, true] {
                for origin in kepts() {
                    for takeover in kepts() {
                        all.push(Some(Entry {
                            mode,
                            object: object(n),
                            exec: false,
                            private,
                            origin,
                            takeover,
                        }));
                    }
                }
            }
        }
    }
    all
}

fn lives() -> Vec<Live> {
    let mut all = vec![Live::Absent, Live::Stable, Live::Other];
    for n in [1, 2, 3] {
        all.push(Live::Span { digest: object(n) });
        for perm in PERMS {
            all.push(Live::Node {
                object: object(n),
                perm,
            });
        }
    }
    all
}

/// A `Node` *is* an entry: its object, and no bit for group or others exactly
/// when the entry is private.
fn is(entry: &Entry, live: &Live) -> bool {
    matches!(live, Live::Node { object, perm }
        if *object == entry.object && (perm & 0o077 == 0) == entry.private)
}

fn exactly(kept: &Kept, live: &Live) -> bool {
    matches!(live, Live::Node { object, perm } if *object == kept.object && *perm == kept.perm)
}

fn own(from: Option<&Entry>, live: &Live) -> bool {
    matches!(live, Live::Stable)
        || from.is_some_and(|from| {
            is(from, live) || matches!(live, Live::Span { digest } if *digest == from.object)
        })
}

fn met(to: &Entry, live: &Live) -> bool {
    match to.mode {
        Mode::Link => matches!(live, Live::Stable),
        Mode::Copy => is(to, live),
        Mode::Block | Mode::Patch => matches!(live, Live::Span { digest } if *digest == to.object),
        Mode::Seed => !matches!(live, Live::Absent | Live::Stable),
        Mode::Absent => matches!(live, Live::Absent),
    }
}

/// The table of deploy.md: `Some(row)` is the cell of the first row that
/// applies, in the column the two entries select.
fn table(from: Option<&Entry>, to: Option<&Entry>, live: &Live) -> Action {
    let absent = matches!(live, Live::Absent);
    match (to, from.and_then(|from| from.origin)) {
        // `to` present
        (Some(to), _) => {
            let names = |kept: Option<Kept>| kept.is_some_and(|kept| exactly(&kept, live));
            if met(to, live) {
                Action::Nothing
            } else if absent || own(from, live) || is(to, live) {
                Action::Install
            } else if names(to.origin) || names(to.takeover) {
                Action::Displace
            } else {
                Action::Drift
            }
        }
        // `to` absent, nothing stood there
        (None, None) => {
            if !absent && own(from, live) && from.is_some() {
                Action::Remove
            } else {
                Action::Nothing
            }
        }
        // `to` absent, the origin is `kept`
        (None, Some(kept)) => {
            if exactly(&kept, live) {
                Action::Nothing
            } else if absent || own(from, live) {
                Action::Restore(kept)
            } else {
                Action::Unrestored(kept)
            }
        }
    }
}

// claim: DEP-3
#[test]
fn rfc_table() {
    let entries = entries();
    let lives = lives();
    let mut cases = 0u32;
    for from in &entries {
        for to in &entries {
            for live in &lives {
                let expected = table(from.as_ref(), to.as_ref(), live);
                assert_eq!(
                    decide(from.as_ref(), to.as_ref(), live),
                    expected,
                    "from {from:?} to {to:?} live {live:?}"
                );
                cases += 1;
            }
        }
    }
    let entries = u32::try_from(entries.len()).expect("entries");
    assert_eq!(cases, entries * entries * 21);
    assert_eq!(entries, 1 + 6 * 2 * 2 * 7 * 7);
    // With neither entry, nothing is done, whatever stands there.
    for live in &lives {
        assert_eq!(decide(None, None, live), Action::Nothing);
    }
}

/// The rows a reader looks for, one input each.
#[test]
fn rows_by_example() {
    let kept = Kept {
        object: object(3),
        perm: 0o664,
    };
    let entry = |mode, n, origin| Entry {
        mode,
        object: object(n),
        exec: false,
        private: false,
        origin,
        takeover: None,
    };
    let node = |n, perm| Live::Node {
        object: object(n),
        perm,
    };
    let link = entry(Mode::Link, 1, None);
    let copy = entry(Mode::Copy, 1, None);
    let took = entry(Mode::Copy, 1, Some(kept));
    // `to` present.
    assert_eq!(decide(None, Some(&link), &Live::Stable), Action::Nothing);
    assert_eq!(decide(None, Some(&copy), &node(1, 0o664)), Action::Nothing);
    assert_eq!(decide(None, Some(&link), &Live::Absent), Action::Install);
    assert_eq!(
        decide(Some(&copy), Some(&link), &node(1, 0o644)),
        Action::Install
    );
    assert_eq!(decide(None, Some(&link), &node(1, 0o664)), Action::Install);
    assert_eq!(decide(None, Some(&took), &node(3, 0o664)), Action::Displace);
    assert_eq!(decide(None, Some(&took), &node(3, 0o644)), Action::Drift);
    assert_eq!(decide(None, Some(&link), &node(1, 0o600)), Action::Drift);
    assert_eq!(decide(None, Some(&link), &Live::Other), Action::Drift);
    // `to` absent, nothing stood there.
    assert_eq!(decide(Some(&link), None, &Live::Absent), Action::Nothing);
    assert_eq!(decide(Some(&link), None, &Live::Stable), Action::Remove);
    assert_eq!(decide(Some(&copy), None, &node(2, 0o644)), Action::Nothing);
    // `to` absent, the origin is `kept`.
    assert_eq!(decide(Some(&took), None, &node(3, 0o664)), Action::Nothing);
    assert_eq!(
        decide(Some(&took), None, &Live::Absent),
        Action::Restore(kept)
    );
    assert_eq!(
        decide(Some(&took), None, &node(1, 0o644)),
        Action::Restore(kept)
    );
    assert_eq!(
        decide(Some(&took), None, &node(3, 0o644)),
        Action::Unrestored(kept)
    );
    assert_eq!(
        decide(Some(&took), None, &Live::Other),
        Action::Unrestored(kept)
    );
}

#[test]
fn known_and_evicted_by_example() {
    let kept = Kept {
        object: object(3),
        perm: 0o664,
    };
    let entry = |mode, n, origin| Entry {
        mode,
        object: object(n),
        exec: false,
        private: false,
        origin,
        takeover: None,
    };
    let node = |n, perm| Live::Node {
        object: object(n),
        perm,
    };
    let old = entry(Mode::Copy, 1, Some(kept));
    let new = entry(Mode::Link, 2, None);
    let block = entry(Mode::Block, 2, None);
    let copy = entry(Mode::Copy, 1, None);
    assert!(known(Some(&old), Some(&new), &Live::Stable));
    assert!(known(Some(&old), Some(&new), &node(1, 0o664)));
    assert!(known(Some(&old), Some(&new), &node(2, 0o644)));
    assert!(known(Some(&old), Some(&new), &node(3, 0o664)));
    // Other bits than the origin had, another private bit, other bytes.
    assert!(!known(Some(&old), Some(&new), &node(3, 0o644)));
    assert!(!known(Some(&old), Some(&new), &node(1, 0o600)));
    assert!(!known(Some(&old), Some(&new), &node(4, 0o644)));
    assert!(!known(Some(&old), Some(&new), &Live::Other));
    // Only the take-over of this switch vouches for an object.
    let taking = Entry {
        takeover: Some(kept),
        ..copy
    };
    assert!(known(None, Some(&taking), &node(3, 0o664)));
    assert!(!known(Some(&taking), Some(&copy), &node(3, 0o664)));
    // At a block destination the file is the user's.
    assert!(!known(Some(&old), Some(&block), &node(1, 0o644)));
    assert!(!known(
        Some(&block),
        None,
        &Live::Span { digest: object(2) }
    ));
    assert!(!known(Some(&block), None, &Live::Stable));

    let evicts = |takeover| evicted(Some(&Entry { takeover, ..old }));
    let edit = Kept {
        object: object(3),
        perm: 0o644,
    };
    // The origin has its name in the ledger; an edit that is taken over has none.
    assert_eq!(evicts(None), None);
    assert_eq!(evicts(Some(kept)), None);
    assert_eq!(evicts(Some(edit)), Some(edit));
    assert_eq!(evicted(None), None);
}

/// claim: DEP-4
/// claim: DEP-59
#[test]
fn an_origin_is_kept_once() {
    let kept = |n| Kept {
        object: object(n),
        perm: 0o644,
    };
    let to = Entry {
        mode: Mode::Copy,
        object: object(1),
        exec: false,
        private: false,
        origin: Some(kept(2)),
        takeover: Some(kept(3)),
    };
    assert_eq!(carry(Held::Never, to).origin, Some(kept(2)));
    assert_eq!(carry(Held::Absent, to).origin, None);
    assert_eq!(carry(Held::Node(kept(4)), to).origin, Some(kept(4)));
    assert_eq!(carry(Held::Node(kept(4)), to).takeover, Some(kept(3)));

    let live = Live::Node {
        object: object(1),
        perm: 0o644,
    };
    assert!(keeps(&Held::Never, None, &live, &Action::Nothing));
    assert!(keeps(&Held::Never, None, &live, &Action::Install));
    assert!(!keeps(&Held::Never, None, &live, &Action::Drift));
    assert!(!keeps(&Held::Never, Some(&to), &live, &Action::Nothing));
    assert!(!keeps(&Held::Never, None, &Live::Absent, &Action::Install));
    assert!(!keeps(&Held::Absent, None, &live, &Action::Install));
    assert!(!keeps(&Held::Node(kept(4)), None, &live, &Action::Install));
}

/// The permission functions are written with octal digits so that their
/// proofs are arithmetic; here they are the usual masks, on every value of
/// the twelve bits.
#[test]
fn permission_bits_are_the_masks() {
    for perm in 0..=0o7777u16 {
        assert_eq!(private(perm), perm & 0o077 == 0, "{perm:o}");
        assert_eq!(executable(perm), perm & 0o111 != 0, "{perm:o}");
        assert_eq!(landing(Some(perm), false), perm & !0o111, "{perm:o}");
        assert_eq!(
            landing(Some(perm), true),
            perm | ((perm & 0o444) >> 2),
            "{perm:o}"
        );
        for exec in [false, true] {
            for private_bit in [false, true] {
                let entry = Entry {
                    mode: Mode::Copy,
                    object: object(1),
                    exec,
                    private: private_bit,
                    origin: None,
                    takeover: None,
                };
                let landed = landing(Some(perm), exec);
                let wrote = written(&entry, Some(perm));
                assert_eq!(wrote & 0o111 != 0, exec, "{perm:o}");
                assert_eq!(wrote & 0o077 == 0, private_bit, "{perm:o}");
                let fits = (landed & 0o111 != 0) == exec && (landed & 0o077 == 0) == private_bit;
                let expected = if fits {
                    landed
                } else {
                    bits(exec, private_bit)
                };
                assert_eq!(wrote, expected, "{perm:o}");
            }
        }
    }
    assert_eq!(landing(None, false), 0o644);
    assert_eq!(landing(None, true), 0o755);
    assert_eq!(
        [
            bits(false, false),
            bits(true, false),
            bits(false, true),
            bits(true, true)
        ],
        [0o644, 0o755, 0o600, 0o700]
    );
    // The lines of deploy.md: an updated copy keeps a 0664, a private file
    // stays private, and a rollback over other identity bits gets exactly `bits`.
    let copy = |private| Entry {
        mode: Mode::Copy,
        object: object(1),
        exec: false,
        private,
        origin: None,
        takeover: None,
    };
    assert_eq!(written(&copy(false), Some(0o664)), 0o664);
    assert_eq!(written(&copy(true), Some(0o600)), 0o600);
    assert_eq!(written(&copy(false), Some(0o600)), 0o644);
    assert_eq!(written(&copy(true), Some(0o644)), 0o600);
    assert_eq!(written(&copy(true), None), 0o600);
}

// claim: DEP-52
#[test]
fn paths_cross_above_and_below_with_case_folded() {
    use gripsack_kernel::crossing::{crosses, needed};
    let list = |paths: &[&str]| -> Vec<Vec<u8>> {
        paths.iter().map(|path| path.as_bytes().to_vec()).collect()
    };
    let dests = list(&["~/.a", "~/.cfg/Plugin/x", "~/.cfg/plugin2"]);
    assert_eq!(crosses(b"~/.cfg/plugin", &dests), Some(1));
    assert_eq!(crosses(b"~/.CFG", &dests), Some(1));
    assert_eq!(crosses(b"~/.cfg/plugin/x/y", &dests), Some(1));
    // The same path, a sibling and a longer name do not cross.
    assert_eq!(crosses(b"~/.a", &dests), None);
    assert_eq!(crosses(b"~/.cfg/plugin3", &dests), None);
    assert_eq!(crosses(b"~/.cfg/plug", &dests), None);
    assert_eq!(crosses(b"~/.b", &[]), None);
    assert!(needed(b"~/.cfg", &dests));
    assert!(!needed(b"~/.cfg/plugin2", &dests));
    assert!(!needed(b"~/.cfg/plugin/x", &dests));
}

// claim: DEP-52
#[test]
fn a_leaving_path_clears_when_nothing_of_the_users_stays() {
    use gripsack_kernel::crossing::{Clearance, clears};
    let entry = |mode| Entry {
        mode,
        object: object(1),
        exec: false,
        private: false,
        origin: None,
        takeover: None,
    };
    let node = |n| Live::Node {
        object: object(n),
        perm: 0o644,
    };
    let ours = entry(Mode::Copy);
    let mut had = entry(Mode::Copy);
    had.origin = Some(Kept {
        object: object(4),
        perm: 0o640,
    });
    let own = node(1);
    let edit = node(9);
    for (from, live, consented, below, want) in [
        (&ours, &own, false, false, Clearance::Clear),
        (&ours, &Live::Absent, false, true, Clearance::Clear),
        (&ours, &edit, false, false, Clearance::Blocked),
        (&ours, &edit, true, false, Clearance::Blocked),
        (&ours, &edit, true, true, Clearance::Aside),
        (&had, &own, false, false, Clearance::Blocked),
        (&had, &own, true, false, Clearance::Release),
        (&had, &Live::Absent, true, true, Clearance::Release),
        (&had, &edit, true, false, Clearance::Blocked),
    ] {
        assert!(clears(from, live, true, consented, below) == want);
        // Another case may be another path or the same one.
        assert!(clears(from, live, false, consented, below) == Clearance::Blocked);
    }
    let block = entry(Mode::Block);
    assert!(clears(&block, &Live::Absent, true, false, false) == Clearance::Blocked);
}
