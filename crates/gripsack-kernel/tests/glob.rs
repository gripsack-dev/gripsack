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
