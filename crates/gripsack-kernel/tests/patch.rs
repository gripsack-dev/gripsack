//! Spec: docs/spec/patch.md
//!
//! The owned keys of a document (`patch`), over every small cell.
use gripsack_kernel::Digest;
use gripsack_kernel::patch::{Cell, Reading, forsaken, patched, reading, theirs, wanted};

fn values() -> [Option<u8>; 4] {
    [None, Some(1), Some(2), Some(3)]
}

fn digest(value: Option<u8>) -> Option<Digest> {
    value.map(|byte| Digest::from_bytes([byte; 32]))
}

fn cell(live: Option<u8>, from: Option<u8>, to: Option<u8>, origin: Option<u8>) -> Cell {
    Cell {
        live: digest(live),
        from: digest(from),
        to: digest(to),
        origin: digest(origin),
    }
}

/// claim: DEP-69
/// Put and undo give each key back what it had, and leave what no one owns.
#[test]
fn undo_gives_back_what_was_there() {
    for had in values() {
        assert_eq!(wanted(&cell(had, None, None, None)), digest(had));
        for wrote in values().into_iter().flatten() {
            let after = wanted(&cell(had, None, Some(wrote), None));
            assert_eq!(after, digest(Some(wrote)));
            let undone = wanted(&Cell {
                live: after,
                ..cell(None, Some(wrote), None, had)
            });
            assert_eq!(undone, digest(had));
        }
    }
}

/// claim: DEP-70
/// A value neither generation wrote is replaced only with consent, and undo
/// neither overwrites it nor forgets what it stands over.
#[test]
fn what_the_user_wrote_is_theirs() {
    for live in values() {
        for from in values() {
            for to in values() {
                for origin in values() {
                    let one = cell(live, from, to, origin);
                    let foreign = live.is_some() && live != from;
                    assert_eq!(theirs(&one), to.is_some() && foreign && live != to);
                    if to.is_none() && foreign {
                        assert_eq!(wanted(&one), digest(live));
                        let lost = from.is_some() && live != origin;
                        assert_eq!(forsaken(&one), digest(origin.filter(|_| lost)));
                    }
                }
            }
        }
    }
}

/// claim: DEP-70
#[test]
fn a_document_reads_as_its_worst_key() {
    let met = || cell(Some(1), Some(1), Some(1), None);
    let ours = || cell(Some(1), Some(1), Some(2), None);
    let foreign = || cell(Some(3), Some(1), Some(2), None);
    let rest = || cell(Some(9), None, None, None);
    assert!(matches!(reading(&[met(), rest()]), Reading::Met));
    assert!(matches!(reading(&[met(), ours(), rest()]), Reading::Ours));
    assert!(matches!(reading(&[foreign(), ours()]), Reading::Theirs));
    assert_eq!(
        patched(&[ours(), rest()]),
        [digest(Some(2)), digest(Some(9))]
    );
}
