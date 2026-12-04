//! Spec: docs/spec/lock.md
//!
//! Version choice by example. What holds for every input is a theorem
//! (proofs/Kernel/Version.lean).
use gripsack_kernel::version::{Tag, admits, choose, greater};

fn tag(parts: &[u64]) -> Tag {
    Tag {
        parts: parts.to_vec(),
        prerelease: false,
    }
}

fn pre(parts: &[u64]) -> Tag {
    Tag {
        parts: parts.to_vec(),
        prerelease: true,
    }
}

// claim: LOCK-4
#[test]
fn the_greatest_version_is_chosen_not_the_latest_release() {
    // A patch for an old series published last: the list is newest first.
    let tags = [tag(&[13, 0, 2]), tag(&[14, 1, 1]), tag(&[14, 1, 0])];
    assert_eq!(choose(&tags, &[]), Some(1));
    assert_eq!(choose(&tags, &[14]), Some(1));
    assert_eq!(choose(&tags, &[14, 1, 0]), Some(2));
    assert_eq!(choose(&tags, &[13]), Some(0));
    assert_eq!(choose(&tags, &[15]), None);
    assert_eq!(choose(&[], &[]), None);
}

// claim: LOCK-4
#[test]
fn a_prerelease_and_a_tag_that_is_no_version_are_never_chosen() {
    let tags = [pre(&[15, 0, 0]), tag(&[]), tag(&[14, 1, 1])];
    assert_eq!(choose(&tags, &[]), Some(2));
    assert_eq!(choose(&tags, &[15]), None);
    assert_eq!(choose(&[tag(&[]), pre(&[1])], &[]), None);
}

// claim: LOCK-4
#[test]
fn parts_are_numbers_and_equal_versions_keep_the_earlier_tag() {
    // 0.10 is greater than 0.9; `14` is not a prefix of `140`.
    let tags = [tag(&[0, 9, 0]), tag(&[0, 10, 0]), tag(&[0, 10, 0])];
    assert_eq!(choose(&tags, &[0]), Some(1));
    assert_eq!(choose(&[tag(&[140, 0])], &[14]), None);
    // A version that continues another is the greater one.
    assert_eq!(choose(&[tag(&[1, 2]), tag(&[1, 2, 0])], &[1]), Some(1));
    // The requirement may be the whole version.
    assert_eq!(choose(&[tag(&[1, 2])], &[1, 2]), Some(0));
    assert_eq!(choose(&[tag(&[1, 2])], &[1, 2, 0]), None);
}

// claim: LOCK-11
#[test]
fn a_glibc_is_admitted_when_it_is_not_greater_than_the_target() {
    for (target, needs, want) in [
        (&[2, 28][..], &[2, 28][..], true),
        (&[2, 28], &[2, 17], true),
        // As numbers, not as text.
        (&[2, 28], &[2, 9], true),
        (&[2, 9], &[2, 28], false),
        (&[2, 28], &[2, 34], false),
        (&[2, 39], &[2, 34], true),
        (&[2, 28], &[3, 0], false),
        (&[3, 0], &[2, 99], true),
        // A static program needs nothing.
        (&[2, 28], &[], true),
        (&[], &[], true),
        (&[], &[2, 17], false),
    ] {
        assert_eq!(admits(target, needs), want, "{target:?} {needs:?}");
        assert_eq!(greater(needs, target), !want, "{target:?} {needs:?}");
    }
}
