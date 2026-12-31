//! Spec: docs/spec/deploy.md
//!
//! The converge machine against the command table of deploy.md, row by row:
//! each test feeds `step` the events a driver would return and compares every
//! command. The properties that hold for every state and event are theorems
//! (proofs/Kernel/Converge.lean); these are the rows a reader looks for.
use gripsack_kernel::converge::{
    Command, Converge, Cut, End, Event, Fill, Note, Phase, RETRIES, start, step,
};
use gripsack_kernel::deploy::{Entry, Kept, Live, Manifest, Mode, Slot};
use gripsack_kernel::{DestId, Digest};

fn object(n: u8) -> Digest {
    Digest::from_bytes([n; 32])
}

fn entry(mode: Mode, n: u8) -> Entry {
    Entry {
        mode,
        object: object(n),
        exec: false,
        private: false,
        origin: None,
        takeover: None,
    }
}

fn took(mode: Mode, n: u8, kept: Kept) -> Entry {
    Entry {
        origin: Some(kept),
        ..entry(mode, n)
    }
}

fn node(n: u8, perm: u16) -> Live {
    Live::Node {
        object: object(n),
        perm,
    }
}

fn manifest(slots: &[(u32, Entry)]) -> Manifest {
    let slots = slots
        .iter()
        .map(|(dest, entry)| Slot {
            dest: DestId::new(*dest),
            entry: *entry,
        })
        .collect();
    Manifest::new(slots, object(9)).expect("ascending destinations")
}

fn seen(live: Live) -> Event {
    Event::Observed {
        live,
        temporary: None,
    }
}

const D: u32 = 7;

fn d() -> DestId {
    DestId::new(D)
}

/// Feed the events in order and require the command each one is answered
/// with; the first command is `start`'s.
fn replay(from: Manifest, to: Manifest, first: Command, script: Vec<(Event, Command)>) -> Converge {
    let (mut state, command) = start(from, to);
    assert_eq!(command, first, "start");
    for (index, (event, expected)) in script.into_iter().enumerate() {
        let (next, command) = step(state, event);
        assert_eq!(command, expected, "step {index}");
        state = next;
    }
    state
}

/// The end of the list, for a converge that started from a generation.
fn end() -> Vec<(Event, Command)> {
    vec![
        (Event::Synced, Command::Announce),
        (Event::Done, Command::ClearPending),
        (Event::Done, Command::Halt(End::Settled)),
    ]
}

fn then(mut script: Vec<(Event, Command)>, rest: Vec<(Event, Command)>) -> Vec<(Event, Command)> {
    script.extend(rest);
    script
}

#[test]
fn nothing_is_the_next_destination() {
    // A link in both generations is observed, and nothing is written (D-0046).
    let link = entry(Mode::Link, 1);
    let state = replay(
        manifest(&[(D, link), (D + 1, link)]),
        manifest(&[(D, link), (D + 1, link)]),
        Command::Observe(d()),
        then(
            vec![
                (seen(Live::Stable), Command::Observe(DestId::new(D + 1))),
                (seen(Live::Stable), Command::Sync),
            ],
            end(),
        ),
    );
    assert_eq!(*state.phase(), Phase::Halted(End::Settled));
}

#[test]
fn drift_is_reported_and_left() {
    replay(
        Manifest::vacant(),
        manifest(&[(D, entry(Mode::Copy, 1))]),
        Command::Observe(d()),
        vec![
            (seen(node(2, 0o644)), Command::Report(d(), Note::Drift)),
            (Event::Done, Command::Sync),
        ],
    );
}

#[test]
fn unrestored_is_recorded_then_reported() {
    let kept = Kept {
        object: object(3),
        perm: 0o600,
    };
    replay(
        manifest(&[(D, took(Mode::Copy, 1, kept))]),
        manifest(&[]),
        Command::Observe(d()),
        vec![
            (seen(node(2, 0o644)), Command::Record(d(), kept)),
            (Event::Stored, Command::Observe(d())),
            (seen(node(2, 0o644)), Command::Report(d(), Note::Unrestored)),
            (Event::Done, Command::Sync),
        ],
    );
}

#[test]
fn install_into_absence_is_a_create() {
    let copy = entry(Mode::Copy, 1);
    let fill = Fill::Node {
        object: object(1),
        perm: 0o644,
    };
    replay(
        manifest(&[]),
        manifest(&[(D, copy)]),
        Command::Observe(d()),
        vec![
            (seen(Live::Absent), Command::Create(d(), fill)),
            (Event::Created, Command::Sync),
        ],
    );
    replay(
        manifest(&[]),
        manifest(&[(D, entry(Mode::Link, 1))]),
        Command::Observe(d()),
        vec![
            (seen(Live::Absent), Command::Create(d(), Fill::Link)),
            (Event::Created, Command::Sync),
        ],
    );
    // `Exists`: observe again, at most three times, then `Raced`.
    let mut script = Vec::new();
    for _ in 0..RETRIES {
        script.push((seen(Live::Absent), Command::Create(d(), fill)));
        script.push((Event::Exists, Command::Observe(d())));
    }
    script.push((seen(Live::Absent), Command::Create(d(), fill)));
    script.push((Event::Exists, Command::Report(d(), Note::Raced)));
    script.push((Event::Done, Command::Sync));
    replay(
        manifest(&[]),
        manifest(&[(D, copy)]),
        Command::Observe(d()),
        script,
    );
}

#[test]
fn install_over_an_object_is_an_exchange_that_is_examined() {
    let old = entry(Mode::Copy, 1);
    let new = entry(Mode::Copy, 2);
    // An updated copy keeps the bits it had: 0664 stays 0664.
    let fill = Fill::Node {
        object: object(2),
        perm: 0o664,
    };
    replay(
        manifest(&[(D, old)]),
        manifest(&[(D, new)]),
        Command::Observe(d()),
        vec![
            (seen(node(1, 0o664)), Command::Exchange(d(), fill)),
            (Event::Exchanged(node(1, 0o664)), Command::Discard(d())),
            (Event::Done, Command::Sync),
        ],
    );
    // An edit between the observation and the exchange comes out and is kept.
    replay(
        manifest(&[(D, old)]),
        manifest(&[(D, new)]),
        Command::Observe(d()),
        vec![
            (seen(node(1, 0o664)), Command::Exchange(d(), fill)),
            (Event::Exchanged(node(5, 0o664)), Command::Keep(d())),
            (Event::Stored, Command::Report(d(), Note::Displaced)),
            (Event::Done, Command::Sync),
        ],
    );
    // A chmod 600 in between is an edit: other private bit, same bytes.
    replay(
        manifest(&[(D, old)]),
        manifest(&[(D, new)]),
        Command::Observe(d()),
        vec![
            (
                seen(node(1, 0o644)),
                Command::Exchange(
                    d(),
                    Fill::Node {
                        object: object(2),
                        perm: 0o644,
                    },
                ),
            ),
            (Event::Exchanged(node(1, 0o600)), Command::Keep(d())),
            (Event::Stored, Command::Report(d(), Note::Displaced)),
            (Event::Done, Command::Sync),
        ],
    );
    // `Missing`: observe again.
    replay(
        manifest(&[(D, old)]),
        manifest(&[(D, new)]),
        Command::Observe(d()),
        vec![
            (seen(node(1, 0o664)), Command::Exchange(d(), fill)),
            (Event::Missing, Command::Observe(d())),
            (
                seen(Live::Absent),
                Command::Create(
                    d(),
                    Fill::Node {
                        object: object(2),
                        perm: 0o644,
                    },
                ),
            ),
            (Event::Created, Command::Sync),
        ],
    );
}

#[test]
fn displace_only_what_the_generation_records() {
    let kept = Kept {
        object: object(3),
        perm: 0o600,
    };
    // The private file that was taken over keeps its bits and stays private.
    let private = Entry {
        private: true,
        ..took(Mode::Copy, 1, kept)
    };
    replay(
        manifest(&[]),
        manifest(&[(D, private)]),
        Command::Observe(d()),
        vec![
            (
                seen(node(3, 0o600)),
                Command::Exchange(
                    d(),
                    Fill::Node {
                        object: object(1),
                        perm: 0o600,
                    },
                ),
            ),
            (Event::Exchanged(node(3, 0o600)), Command::Discard(d())),
            (Event::Done, Command::Sync),
        ],
    );
    // The same bytes with other bits are not what was recorded: Drift.
    replay(
        manifest(&[]),
        manifest(&[(D, private)]),
        Command::Observe(d()),
        vec![
            (seen(node(3, 0o640)), Command::Report(d(), Note::Drift)),
            (Event::Done, Command::Sync),
        ],
    );
}

#[test]
fn remove_is_a_withdraw_that_is_examined() {
    let link = entry(Mode::Link, 1);
    replay(
        manifest(&[(D, link)]),
        manifest(&[]),
        Command::Observe(d()),
        vec![
            (seen(Live::Stable), Command::Withdraw(d())),
            (Event::Withdrawn(Live::Stable), Command::Discard(d())),
            (Event::Done, Command::Sync),
        ],
    );
    replay(
        manifest(&[(D, link)]),
        manifest(&[]),
        Command::Observe(d()),
        vec![
            (seen(Live::Stable), Command::Withdraw(d())),
            (Event::Withdrawn(node(4, 0o644)), Command::Keep(d())),
            (Event::Stored, Command::Report(d(), Note::Displaced)),
            (Event::Done, Command::Sync),
        ],
    );
}

#[test]
fn restore_is_one_step() {
    let kept = Kept {
        object: object(3),
        perm: 0o664,
    };
    let back = Fill::Node {
        object: object(3),
        perm: 0o664,
    };
    let old = took(Mode::Link, 1, kept);
    // Over Gripsack's own object: one exchange, never a withdraw and a create.
    replay(
        manifest(&[(D, old)]),
        manifest(&[]),
        Command::Observe(d()),
        vec![
            (seen(Live::Stable), Command::Exchange(d(), back)),
            (Event::Exchanged(Live::Stable), Command::Discard(d())),
            (Event::Done, Command::Sync),
        ],
    );
    // Into absence: a create, with all twelve bits.
    replay(
        manifest(&[(D, old)]),
        manifest(&[]),
        Command::Observe(d()),
        vec![
            (seen(Live::Absent), Command::Create(d(), back)),
            (Event::Created, Command::Sync),
        ],
    );
    // It is back: nothing.
    replay(
        manifest(&[(D, old)]),
        manifest(&[]),
        Command::Observe(d()),
        vec![(seen(node(3, 0o664)), Command::Sync)],
    );
    // A restore that is raced away four times is recorded before it is given up.
    let mut script = Vec::new();
    for _ in 0..RETRIES {
        script.push((seen(Live::Absent), Command::Create(d(), back)));
        script.push((Event::Exists, Command::Observe(d())));
    }
    script.push((seen(Live::Absent), Command::Create(d(), back)));
    script.push((Event::Exists, Command::Record(d(), kept)));
    script.push((Event::Stored, Command::Observe(d())));
    script.push((seen(Live::Absent), Command::Create(d(), back)));
    script.push((Event::Exists, Command::Report(d(), Note::Raced)));
    script.push((Event::Done, Command::Sync));
    replay(
        manifest(&[(D, old)]),
        manifest(&[]),
        Command::Observe(d()),
        script,
    );
}

#[test]
fn what_a_take_over_evicts_is_recorded_before_the_decision() {
    let kept = |n| Kept {
        object: object(n),
        perm: 0o600,
    };
    let taking = |takeover| Entry {
        takeover: Some(takeover),
        ..took(Mode::Link, 2, kept(3))
    };
    // An edit of a managed file: only its record will name it.
    replay(
        manifest(&[(D, took(Mode::Link, 1, kept(3)))]),
        manifest(&[(D, taking(kept(4)))]),
        Command::Observe(d()),
        vec![
            (seen(node(4, 0o600)), Command::Record(d(), kept(4))),
            (Event::Stored, Command::Observe(d())),
            (seen(node(4, 0o600)), Command::Exchange(d(), Fill::Link)),
        ],
    );
    // The origin has its name in the ledger: no record.
    replay(
        manifest(&[]),
        manifest(&[(D, taking(kept(3)))]),
        Command::Observe(d()),
        vec![(seen(node(3, 0o600)), Command::Exchange(d(), Fill::Link))],
    );
    // A rollback carries the origin like any switch: no record.
    replay(
        manifest(&[(D, took(Mode::Link, 1, kept(3)))]),
        manifest(&[(D, took(Mode::Link, 2, kept(3)))]),
        Command::Observe(d()),
        vec![(seen(Live::Stable), Command::Sync)],
    );
}

#[test]
fn a_temporary_left_by_a_crash_is_examined_first() {
    let old = entry(Mode::Copy, 1);
    let new = entry(Mode::Copy, 2);
    let stale = |out| Event::Observed {
        live: node(2, 0o644),
        temporary: Some(out),
    };
    // What the exchange took out before the crash was Gripsack's own.
    replay(
        manifest(&[(D, old)]),
        manifest(&[(D, new)]),
        Command::Observe(d()),
        vec![
            (stale(node(1, 0o644)), Command::Discard(d())),
            (Event::Done, Command::Observe(d())),
            (seen(node(2, 0o644)), Command::Sync),
        ],
    );
    // It was the user's: kept, reported, and only then the decision.
    replay(
        manifest(&[(D, old)]),
        manifest(&[(D, new)]),
        Command::Observe(d()),
        vec![
            (stale(node(5, 0o644)), Command::Keep(d())),
            (Event::Stored, Command::Report(d(), Note::Displaced)),
            (Event::Done, Command::Observe(d())),
            (seen(node(2, 0o644)), Command::Sync),
        ],
    );
}

#[test]
fn a_block_is_spliced() {
    let read = Kept {
        object: object(5),
        perm: 0o600,
    };
    let wrote = Kept {
        object: object(6),
        perm: 0o600,
    };
    let from = manifest(&[]);
    let to = || manifest(&[(D, entry(Mode::Block, 1))]);
    // What came out is what was read, bytes and bits: discard, observe again.
    replay(
        from,
        to(),
        Command::Observe(d()),
        vec![
            (seen(Live::Absent), Command::Splice(d(), Cut::Upsert)),
            (
                Event::Spliced {
                    read,
                    wrote,
                    out: node(5, 0o600),
                },
                Command::Discard(d()),
            ),
            (Event::Done, Command::Observe(d())),
            (seen(Live::Span { digest: object(1) }), Command::Sync),
        ],
    );
    // A chmod between the read and the exchange: the file goes back, and what
    // returns is discarded only when it is the very file the splice wrote.
    for (ours, out, kept) in [
        (true, node(6, 0o600), false),
        (false, node(6, 0o600), true),
        (true, node(7, 0o600), true),
        (true, node(6, 0o644), true),
    ] {
        let mut script = vec![
            (seen(Live::Absent), Command::Splice(d(), Cut::Upsert)),
            (
                Event::Spliced {
                    read,
                    wrote,
                    out: node(5, 0o644),
                },
                Command::Revert(d()),
            ),
        ];
        if kept {
            script.push((Event::Reverted { out, ours }, Command::Keep(d())));
            script.push((Event::Stored, Command::Report(d(), Note::Displaced)));
        } else {
            script.push((Event::Reverted { out, ours }, Command::Discard(d())));
        }
        script.push((Event::Done, Command::Observe(d())));
        replay(manifest(&[]), to(), Command::Observe(d()), script);
    }
    // The file did not exist: the splice created it.
    replay(
        manifest(&[]),
        to(),
        Command::Observe(d()),
        vec![
            (seen(Live::Absent), Command::Splice(d(), Cut::Upsert)),
            (Event::Created, Command::Sync),
        ],
    );
    // Removal, and a temporary a crash left at a block destination is kept.
    replay(
        to(),
        manifest(&[]),
        Command::Observe(d()),
        vec![
            (
                Event::Observed {
                    live: Live::Span { digest: object(1) },
                    temporary: Some(node(1, 0o644)),
                },
                Command::Keep(d()),
            ),
            (Event::Stored, Command::Report(d(), Note::Displaced)),
            (Event::Done, Command::Observe(d())),
            (
                seen(Live::Span { digest: object(1) }),
                Command::Splice(d(), Cut::Remove),
            ),
        ],
    );
}

#[test]
fn a_block_over_an_origin_records_it() {
    let kept = Kept {
        object: object(3),
        perm: 0o600,
    };
    let from = || manifest(&[(D, took(Mode::Block, 1, kept))]);
    let own = Live::Span { digest: object(1) };
    // The file that holds the block is the user's: the block is cut out, and
    // the origin is recorded before, never exchanged in over the file.
    replay(
        from(),
        manifest(&[]),
        Command::Observe(d()),
        vec![
            (seen(own), Command::Record(d(), kept)),
            (Event::Stored, Command::Observe(d())),
            (seen(own), Command::Splice(d(), Cut::Remove)),
        ],
    );
    // Nothing stands there: the origin comes back.
    replay(
        from(),
        manifest(&[]),
        Command::Observe(d()),
        vec![
            (
                seen(Live::Absent),
                Command::Create(
                    d(),
                    Fill::Node {
                        object: object(3),
                        perm: 0o600,
                    },
                ),
            ),
            (Event::Created, Command::Sync),
        ],
    );
}

#[test]
fn the_end_of_the_list() {
    // From no generation every hook record is removed, after the sync.
    replay(
        Manifest::vacant(),
        manifest(&[]),
        Command::Sync,
        vec![
            (Event::Synced, Command::ForgetHooks),
            (Event::Done, Command::Announce),
            (Event::Done, Command::ClearPending),
            (Event::Done, Command::Halt(End::Settled)),
            (Event::Done, Command::Halt(End::Settled)),
        ],
    );
    // A generation without destinations is not "no generation".
    replay(manifest(&[]), manifest(&[]), Command::Sync, end());
    // A failed effect halts with `pending` in place; so does a wrong event.
    replay(
        manifest(&[]),
        manifest(&[]),
        Command::Sync,
        vec![
            (Event::Failed, Command::Halt(End::Failed)),
            (Event::Synced, Command::Halt(End::Failed)),
        ],
    );
    replay(
        manifest(&[]),
        manifest(&[]),
        Command::Sync,
        vec![(Event::Done, Command::Halt(End::Refused))],
    );
}

#[test]
fn removals_come_first() {
    // A path respelled: the old spelling is withdrawn before the new one is installed.
    let link = entry(Mode::Link, 1);
    replay(
        manifest(&[(D + 1, link)]),
        manifest(&[(D, link)]),
        Command::Observe(DestId::new(D + 1)),
        vec![
            (seen(Live::Stable), Command::Withdraw(DestId::new(D + 1))),
            (
                Event::Withdrawn(Live::Stable),
                Command::Discard(DestId::new(D + 1)),
            ),
            (Event::Done, Command::Observe(d())),
            (seen(Live::Absent), Command::Create(d(), Fill::Link)),
            (Event::Created, Command::Sync),
        ],
    );
    assert!(
        Manifest::new(
            vec![
                Slot {
                    dest: d(),
                    entry: link
                },
                Slot {
                    dest: d(),
                    entry: link
                }
            ],
            object(9)
        )
        .is_none()
    );
}
