//! Spec: docs/spec/select.md
//!
//! Glob matching for `asset`: `*` is any run of bytes, `?` is one byte, every
//! other byte is itself. One pass with a single remembered star, so the cost
//! is at most `pattern × name`. Proved total (proofs/Kernel/Glob.lean); its
//! agreement with a reference matcher is the differential test `SEL-10`.
use alloc::vec::Vec;

/// An `asset` line: an exact name is a glob without `*` or `?`.
pub struct Glob {
    pub pattern: Vec<u8>,
}

/// What the pattern does at `p` with the next byte of the name.
enum Step {
    /// A star: it may swallow any run.
    Star,
    /// `?` or the byte itself: consume both.
    Byte,
    /// The pattern is over or names another byte.
    Stuck,
}

fn step(pattern: &[u8], p: usize, byte: u8) -> Step {
    if p < pattern.len() {
        let wanted = pattern[p];
        if wanted == b'*' {
            Step::Star
        } else if wanted == b'?' || wanted == byte {
            Step::Byte
        } else {
            Step::Stuck
        }
    } else {
        Step::Stuck
    }
}

/// Whether the whole of `name` matches `pattern`.
pub fn matches(pattern: &[u8], name: &[u8]) -> bool {
    let mut p = 0;
    let mut n = 0;
    // The last star seen: the pattern resumes at `resume`, just after it (so
    // 0 means no star yet), and the star currently swallows the name up to
    // `mark`.
    let mut resume = 0;
    let mut mark = 0;
    while n < name.len() {
        match step(pattern, p, name[n]) {
            Step::Star => {
                p += 1;
                resume = p;
                mark = n;
            }
            Step::Byte => {
                p += 1;
                n += 1;
            }
            Step::Stuck => {
                if resume == 0 {
                    return false;
                }
                mark += 1;
                n = mark;
                p = resume;
            }
        }
    }
    only_stars(pattern, p)
}

/// The rest of the pattern, from `p`, matches the empty name.
fn only_stars(pattern: &[u8], p: usize) -> bool {
    let mut p = p;
    while p < pattern.len() {
        if pattern[p] != b'*' {
            return false;
        }
        p += 1;
    }
    true
}
