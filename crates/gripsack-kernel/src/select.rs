//! Spec: docs/spec/select.md
//!
//! Asset choice: classify each name once into `Facts`, admit the candidates,
//! and pick the one candidate that beats every other under a strict partial
//! order; otherwise refuse. A tool's `asset` bypasses all of it and must match
//! exactly one name.
//!
//! Proved (proofs/Kernel/Select.lean): `classify` is total; `beats` is
//! asymmetric and transitive (`SEL-1`, `SEL-12`); `None` means no candidate
//! and `Many` is nonempty (`SEL-13`). A pick is the unique candidate beating
//! the others (`SEL-2`, `SEL-3`), independent of order (`SEL-4`) and of
//! non-candidates (`SEL-7`), and honours the preferred libc (`SEL-6`).
//! `Named` picks exactly the only matching name (`SEL-5`).
//!
//! Aeneas shape: `while` loops over explicit indexes, and a loop body takes
//! one decision from a helper (`stray`, `outranks`, `open`) rather than a
//! `&&` chain, which the translation cannot join inside a loop.
use crate::glob::{self, Glob};
use crate::retention::{contains_bytes, same_bytes};
use alloc::vec::Vec;

/// `[defaults] libc`; `Musl` when absent.
pub enum Libc {
    Musl,
    Gnu,
}

/// What the manifest asks for: a tool's `asset` gives `Named`, and nothing
/// else is consulted.
pub enum Request {
    Infer(Libc),
    Named(Glob),
}

/// Indexes into `names`. `Many` is ascending.
pub enum Pick {
    One(usize),
    None,
    Many(Vec<usize>),
}

/// The libc an asset name states.
pub enum Linkage {
    Musl,
    Gnu,
    Unknown,
}

/// `Facts::format` of a name with no archive suffix.
pub const BARE: u8 = 5;

/// Everything the rule knows about one asset name.
pub struct Facts {
    /// 0 to 4 for an archive, in order of preference; `BARE` otherwise.
    pub format: u8,
    /// The tokens before the format suffix. The spec's `words` are the body
    /// tokens `word` accepts.
    pub body: Vec<Vec<u8>>,
    pub linux: bool,
    pub x64: bool,
    pub junk: bool,
    pub libc: Linkage,
}

/// An ASCII letter or digit in lower case; 0 for every other byte.
fn lower(byte: u8) -> u8 {
    if between(byte, b'A', b'Z') {
        byte + 32
    } else if between(byte, b'a', b'z') || between(byte, b'0', b'9') {
        byte
    } else {
        0
    }
}

fn between(byte: u8, low: u8, high: u8) -> bool {
    byte >= low && byte <= high
}

/// The lowercase runs of ASCII letters and digits of `name`, in order.
pub fn tokens(name: &[u8]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    let mut run: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < name.len() {
        let byte = lower(name[i]);
        if byte != 0 {
            run.push(byte);
        } else if !run.is_empty() {
            out.push(run);
            run = Vec::new();
        }
        i += 1;
    }
    if !run.is_empty() {
        out.push(run);
    }
    out
}

/// `token` is one of the space-separated words of `list`.
pub fn listed(list: &[u8], token: &[u8]) -> bool {
    let mut start = 0;
    let mut i = 0;
    while i < list.len() {
        if list[i] == b' ' {
            if same_bytes(&list[start..i], token) {
                return true;
            }
            start = i + 1;
        }
        i += 1;
    }
    same_bytes(&list[start..], token)
}

/// `first` at `i - 1` and `second` at `i`, for `i` from 1.
fn pair(body: &[Vec<u8>], i: usize, first: &[u8], second: &[u8]) -> bool {
    same_bytes(&body[i - 1], first) && same_bytes(&body[i], second)
}

/// `first` is directly followed by `second` somewhere in `body`.
fn adjacent(body: &[Vec<u8>], first: &[u8], second: &[u8]) -> bool {
    let mut i = 1;
    while i < body.len() {
        if pair(body, i, first, second) {
            return true;
        }
        i += 1;
    }
    false
}

/// The format a last token names after `tar`, else `BARE`.
fn tarball(last: &[u8]) -> u8 {
    if same_bytes(last, b"gz") {
        0
    } else if same_bytes(last, b"xz") {
        1
    } else if same_bytes(last, b"zst") {
        2
    } else if same_bytes(last, b"bz2") {
        3
    } else {
        BARE
    }
}

/// The format a last token names on its own, else `BARE`.
fn packed(last: &[u8]) -> u8 {
    if same_bytes(last, b"tgz") {
        0
    } else if same_bytes(last, b"txz") {
        1
    } else if listed(b"tbz tbz2", last) {
        3
    } else if same_bytes(last, b"zip") {
        4
    } else {
        BARE
    }
}

/// The format the last tokens name, and how many tokens come before it. A
/// name that is only a suffix has no format.
fn format(tokens: &[Vec<u8>]) -> (u8, usize) {
    let n = tokens.len();
    if n >= 3 && same_bytes(&tokens[n - 2], b"tar") {
        let format = tarball(&tokens[n - 1]);
        if format != BARE {
            return (format, n - 2);
        }
    }
    if n >= 2 {
        let format = packed(&tokens[n - 1]);
        if format != BARE {
            return (format, n - 1);
        }
    }
    (BARE, n)
}

/// A copy of the first `keep` tokens.
fn prefix(tokens: &[Vec<u8>], keep: usize) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if i < keep {
            let mut token: Vec<u8> = Vec::new();
            token.extend_from_slice(&tokens[i]);
            out.push(token);
        }
        i += 1;
    }
    out
}

/// Not an installable payload: a checksum, signature, provenance, text or
/// package file, a debug build, or a `.pkg.tar.*`.
fn junk(tokens: &[Vec<u8>], body: &[Vec<u8>], format: u8) -> bool {
    if contains_bytes(body, b"sbom")
        || contains_bytes(body, b"debug")
        || contains_bytes(body, b"debuginfo")
        || contains_bytes(body, b"dbg")
        || contains_bytes(body, b"dsym")
    {
        return true;
    }
    if format == BARE {
        let n = tokens.len();
        n > 0
            && listed(
                b"sha256 sha256sum sha512 sha512sum sha1 md5 sig asc pem crt cert minisig \
                  sbom spdx cdx intoto jsonl json txt deb rpm apk appimage zsync msi exe dmg pkg",
                &tokens[n - 1],
            )
    } else {
        let n = body.len();
        n > 0 && same_bytes(&body[n - 1], b"pkg")
    }
}

/// Linux, and not Android.
fn linux(body: &[Vec<u8>]) -> bool {
    contains_bytes(body, b"linux") && !contains_bytes(body, b"android")
}

/// x86_64 under any of its names: `64-bit` is how GoReleaser's title case
/// spells it (vale, #631).
fn x64(body: &[Vec<u8>]) -> bool {
    contains_bytes(body, b"amd64")
        || contains_bytes(body, b"x64")
        || adjacent(body, b"x86", b"64")
        || adjacent(body, b"64", b"bit")
}

/// The libc the name states. A static build runs wherever musl does.
fn libc(body: &[Vec<u8>]) -> Linkage {
    if contains_bytes(body, b"musl") || contains_bytes(body, b"static") {
        Linkage::Musl
    } else if contains_bytes(body, b"gnu") || contains_bytes(body, b"glibc") {
        Linkage::Gnu
    } else {
        Linkage::Unknown
    }
}

/// The facts of one asset name. Total: every name has facts.
pub fn classify(name: &[u8]) -> Facts {
    let tokens = tokens(name);
    let (format, keep) = format(&tokens);
    let body = prefix(&tokens, keep);
    Facts {
        format,
        linux: linux(&body),
        x64: x64(&body),
        junk: junk(&tokens, &body, format),
        libc: libc(&body),
        body,
    }
}

/// Step 3: an asset the rule may pick.
pub fn candidate(facts: &Facts) -> bool {
    facts.linux && facts.x64 && !facts.junk
}

/// The asset states the preferred libc.
pub fn preferred(libc: &Linkage, preference: &Libc) -> bool {
    match (libc, preference) {
        (Linkage::Musl, Libc::Musl) | (Linkage::Gnu, Libc::Gnu) => true,
        (Linkage::Musl, Libc::Gnu)
        | (Linkage::Gnu, Libc::Musl)
        | (Linkage::Unknown, Libc::Musl)
        | (Linkage::Unknown, Libc::Gnu) => false,
    }
}

/// P1 as one number, lower is better: the preferred libc first, then an
/// archive before a bare file.
pub fn rank(facts: &Facts, preference: &Libc) -> u8 {
    let libc = if preferred(&facts.libc, preference) {
        0
    } else {
        2
    };
    let bare = if facts.format == BARE { 1 } else { 0 };
    libc + bare
}

/// A token that names the tool: not a platform word and not version-like.
fn word(token: &[u8]) -> bool {
    !listed(
        b"linux unknown x86 64 amd64 x64 bit musl gnu glibc static pc",
        token,
    ) && !version(token)
}

/// Version-like: a digit first, or `v` and then a digit.
fn version(token: &[u8]) -> bool {
    if token.is_empty() {
        false
    } else if between(token[0], b'0', b'9') {
        true
    } else {
        token.len() > 1 && token[0] == b'v' && between(token[1], b'0', b'9')
    }
}

/// `token` is a word that `b` lacks.
fn stray(token: &[u8], b: &[Vec<u8>]) -> bool {
    word(token) && !contains_bytes(b, token)
}

/// Every word of `a` is a token of `b`.
fn within(a: &[Vec<u8>], b: &[Vec<u8>]) -> bool {
    let mut i = 0;
    while i < a.len() {
        if stray(&a[i], b) {
            return false;
        }
        i += 1;
    }
    true
}

/// Token for token.
fn same_tokens(a: &[Vec<u8>], b: &[Vec<u8>]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if !same_bytes(&a[i], &b[i]) {
            return false;
        }
        i += 1;
    }
    true
}

/// Step 4: `a` beats `b` under `preference` by P1, P2 or P3.
pub fn beats(a: &Facts, b: &Facts, preference: &Libc) -> bool {
    let left = rank(a, preference);
    let right = rank(b, preference);
    if left != right {
        return left < right;
    }
    if a.format < b.format && same_tokens(&a.body, &b.body) {
        return true;
    }
    within(&a.body, &b.body) && !within(&b.body, &a.body)
}

fn classify_all(names: &[Vec<u8>]) -> Vec<Facts> {
    let mut out: Vec<Facts> = Vec::new();
    let mut i = 0;
    while i < names.len() {
        out.push(classify(&names[i]));
        i += 1;
    }
    out
}

/// `j` is another candidate, and it beats `i`. Both are indexes of `facts`.
fn outranks(facts: &[Facts], preference: &Libc, j: usize, i: usize) -> bool {
    j != i && candidate(&facts[j]) && beats(&facts[j], &facts[i], preference)
}

/// `j` is another candidate, and `i` does not beat it.
fn unanswered(facts: &[Facts], preference: &Libc, i: usize, j: usize) -> bool {
    j != i && candidate(&facts[j]) && !beats(&facts[i], &facts[j], preference)
}

/// Candidate `i` beats every other candidate. `i` is an index of `facts`.
fn beats_every(facts: &[Facts], preference: &Libc, i: usize) -> bool {
    let mut j = 0;
    while j < facts.len() {
        if unanswered(facts, preference, i, j) {
            return false;
        }
        j += 1;
    }
    true
}

/// Some other candidate beats `i`. `i` is an index of `facts`.
fn beaten(facts: &[Facts], preference: &Libc, i: usize) -> bool {
    let mut j = 0;
    while j < facts.len() {
        if outranks(facts, preference, j, i) {
            return true;
        }
        j += 1;
    }
    false
}

/// `i` is a candidate no other candidate beats.
fn open(facts: &[Facts], preference: &Libc, i: usize) -> bool {
    candidate(&facts[i]) && !beaten(facts, preference, i)
}

/// The candidates no other candidate beats, ascending.
fn unbeaten(facts: &[Facts], preference: &Libc) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    let mut i = 0;
    while i < facts.len() {
        if open(facts, preference, i) {
            out.push(i);
        }
        i += 1;
    }
    out
}

/// The names `asset` matches, ascending.
fn matching(names: &[Vec<u8>], asset: &Glob) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    let mut i = 0;
    while i < names.len() {
        if glob::matches(&asset.pattern, &names[i]) {
            out.push(i);
        }
        i += 1;
    }
    out
}

/// Exactly one is a pick; none and several are refusals.
fn settle(found: Vec<usize>) -> Pick {
    if found.len() == 1 {
        Pick::One(found[0])
    } else if found.is_empty() {
        Pick::None
    } else {
        Pick::Many(found)
    }
}

/// Step 5: the asset of a release, or the refusal. `None` is no candidate
/// left unbeaten; `Many` lists the unbeaten ones.
pub fn select(names: &[Vec<u8>], request: &Request) -> Pick {
    match request {
        Request::Named(asset) => settle(matching(names, asset)),
        Request::Infer(preference) => {
            let facts = classify_all(names);
            let open = unbeaten(&facts, preference);
            if open.len() == 1 && !beats_every(&facts, preference, open[0]) {
                Pick::Many(open)
            } else {
                settle(open)
            }
        }
    }
}
