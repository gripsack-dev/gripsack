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

/// Whether one path component is the recursive wildcard `**`.
fn is_doublestar(part: &[u8]) -> bool {
    part.len() == 2 && part[0] == b'*' && part[1] == b'*'
}

/// What a path pattern does at component `p` with candidate component `comp`.
enum PathStep {
    /// A `**` component: swallows zero or more candidate components.
    DoubleStar,
    /// A non-`**` component matching `comp` via [`matches`]: consume both.
    Comp,
    /// Pattern exhausted or component mismatch.
    Stuck,
}

fn path_step(pattern: &[Vec<u8>], p: usize, comp: &[u8]) -> PathStep {
    if p < pattern.len() {
        let wanted: &[u8] = &pattern[p];
        if is_doublestar(wanted) {
            PathStep::DoubleStar
        } else if matches(wanted, comp) {
            PathStep::Comp
        } else {
            PathStep::Stuck
        }
    } else {
        PathStep::Stuck
    }
}

/// Whether the remaining pattern components from `p` are all `**`.
fn only_doublestars(pattern: &[Vec<u8>], p: usize) -> bool {
    let mut p = p;
    while p < pattern.len() {
        if !is_doublestar(&pattern[p]) {
            return false;
        }
        p += 1;
    }
    true
}

/// Component-wise path glob matching (`HOOK-4`):
/// - a component equal to `b"**"` matches zero or more candidate components;
/// - any other component matches one candidate component via [`matches`].
///
/// Iterative single-remembered-`**` pass in `O(|pattern| * |candidate|)`.
pub fn path(pattern: &[Vec<u8>], candidate: &[Vec<u8>]) -> bool {
    let mut p = 0;
    let mut c = 0;
    let mut resume = 0;
    let mut mark = 0;
    while c < candidate.len() {
        match path_step(pattern, p, &candidate[c]) {
            PathStep::DoubleStar => {
                p += 1;
                resume = p;
                mark = c;
            }
            PathStep::Comp => {
                p += 1;
                c += 1;
            }
            PathStep::Stuck => {
                if resume == 0 {
                    return false;
                }
                mark += 1;
                c = mark;
                p = resume;
            }
        }
    }
    only_doublestars(pattern, p)
}

/// Sound directory-pruning predicate (`HOOK-4`): whether some strict descendant
/// `dir ++ rest` (with `rest` non-empty) can match `pattern`.
pub fn can_enter_below(pattern: &[Vec<u8>], dir: &[Vec<u8>]) -> bool {
    let mut i = 0;
    while i < dir.len() {
        if i >= pattern.len() {
            return false;
        }
        let wanted: &[u8] = &pattern[i];
        if is_doublestar(wanted) {
            return true;
        }
        if !matches(wanted, &dir[i]) {
            return false;
        }
        i += 1;
    }
    i < pattern.len()
}

/// Whether a component contains a glob wildcard (`*` or `?`).
fn has_wildcard(part: &[u8]) -> bool {
    let mut i = 0;
    while i < part.len() {
        if part[i] == b'*' || part[i] == b'?' {
            return true;
        }
        i += 1;
    }
    false
}

/// Byte-for-byte equality on two slices.
fn bytes_same(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Whether `pattern` matches `dir` literally component-for-component (no `*`
/// or `?`) and continues strictly below `dir`, so traversing through a symlink
/// at `dir` must be refused (`HOOK-4`).
pub fn requires_literal_dir(pattern: &[Vec<u8>], dir: &[Vec<u8>]) -> bool {
    if pattern.len() <= dir.len() {
        return false;
    }
    let mut i = 0;
    while i < dir.len() {
        let wanted: &[u8] = &pattern[i];
        if has_wildcard(wanted) || !bytes_same(wanted, &dir[i]) {
            return false;
        }
        i += 1;
    }
    true
}
