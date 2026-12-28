//! Spec: docs/spec/select.md
//!
//! `glob::matches` against a reference matcher, on every pattern and name of
//! up to five bytes over a small alphabet.
use gripsack_kernel::glob::matches;

/// The definition: `*` any run, `?` one byte, all else literal.
fn reference(pattern: &[u8], name: &[u8]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some((b'*', rest)) => (0..=name.len()).any(|skip| reference(rest, &name[skip..])),
        Some((b'?', rest)) => !name.is_empty() && reference(rest, &name[1..]),
        Some((byte, rest)) => name.first() == Some(byte) && reference(rest, &name[1..]),
    }
}

/// Every string over `alphabet` of at most `longest` bytes.
fn strings(alphabet: &[u8], longest: usize) -> Vec<Vec<u8>> {
    let mut all = vec![Vec::new()];
    let mut last = all.clone();
    for _ in 0..longest {
        let mut next = Vec::new();
        for prefix in &last {
            for byte in alphabet {
                let mut longer = prefix.clone();
                longer.push(*byte);
                next.push(longer);
            }
        }
        all.extend(next.iter().cloned());
        last = next;
    }
    all
}

// claim: SEL-10
#[test]
fn differential() {
    let names = strings(b"ab", 5);
    for pattern in strings(b"ab*?", 5) {
        for name in &names {
            assert_eq!(
                matches(&pattern, name),
                reference(&pattern, name),
                "pattern {:?} name {:?}",
                String::from_utf8_lossy(&pattern),
                String::from_utf8_lossy(name)
            );
        }
    }
    assert!(matches(
        b"*-x86_64-unknown-linux-gnu.tar.gz",
        b"libflyline-v1.11.0-x86_64-unknown-linux-gnu.tar.gz"
    ));
    assert!(!matches(
        b"*-x86_64-unknown-linux-gnu.tar.gz",
        b"libflyline-v1.11.0-aarch64-unknown-linux-gnu.tar.gz"
    ));
}

/// Reference recursive component matcher (the former Ring 1 `home::components`).
fn reference_path(pattern: &[&[u8]], parts: &[&[u8]]) -> bool {
    match pattern.split_first() {
        None => parts.is_empty(),
        Some((&b"**", rest)) => {
            reference_path(rest, parts)
                || parts
                    .split_first()
                    .is_some_and(|(_, tail)| reference_path(pattern, tail))
        }
        Some((first, rest)) => parts
            .split_first()
            .is_some_and(|(part, tail)| matches(first, part) && reference_path(rest, tail)),
    }
}

fn path_lists(alphabet: &[&[u8]], longest: usize) -> Vec<Vec<Vec<u8>>> {
    let mut all = vec![Vec::new()];
    let mut last = all.clone();
    for _ in 0..longest {
        let mut next = Vec::new();
        for prefix in &last {
            for comp in alphabet {
                let mut longer = prefix.clone();
                longer.push((*comp).to_vec());
                next.push(longer);
            }
        }
        all.extend(next.iter().cloned());
        last = next;
    }
    all
}

// claim: HOOK-4
#[test]
fn path_differential() {
    use gripsack_kernel::glob::{can_enter_below, path, requires_literal_dir};

    let pat_alpha: &[&[u8]] = &[b"a", b"b", b"*", b"a*", b"?", b"**"];
    let cand_alpha: &[&[u8]] = &[b"a", b"b", b"ab"];
    let candidates = path_lists(cand_alpha, 4);
    for pat in path_lists(pat_alpha, 4) {
        let pat_slices: Vec<&[u8]> = pat.iter().map(Vec::as_slice).collect();
        for cand in &candidates {
            let cand_slices: Vec<&[u8]> = cand.iter().map(Vec::as_slice).collect();
            let got = path(&pat, cand);
            let want = reference_path(&pat_slices, &cand_slices);
            assert_eq!(got, want, "pattern {pat:?} candidate {cand:?}");
            // Soundness of can_enter_below for every strict non-empty prefix split.
            if got {
                for split in 0..cand.len() {
                    assert!(
                        can_enter_below(&pat, &cand[..split]),
                        "can_enter_below missed match: pat={pat:?} dir={:?} full={cand:?}",
                        &cand[..split]
                    );
                }
            }
        }
    }
    let p = |xs: &[&str]| xs.iter().map(|s| s.as_bytes().to_vec()).collect::<Vec<_>>();
    assert!(path(&p(&["dir", "**"]), &p(&["dir"])));
    assert!(path(&p(&["dir", "**"]), &p(&["dir", "a", "b"])));
    assert!(requires_literal_dir(
        &p(&["inputs", "frag", "**"]),
        &p(&["inputs"])
    ));
    assert!(!requires_literal_dir(
        &p(&["inputs", "*"]),
        &p(&["inputs", "x"])
    ));
    assert!(!requires_literal_dir(&p(&["in*", "x"]), &p(&["inputs"])));
    assert!(!requires_literal_dir(&p(&["inputs"]), &p(&["inputs"])));
}
