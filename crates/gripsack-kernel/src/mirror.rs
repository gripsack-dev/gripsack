//! Spec: docs/spec/store.md
//!
//! Download mirrors and tokens: where a URL is requested from, and which
//! request carries a token. A rule rewrites an upstream prefix to a mirror's;
//! it has no field for a digest, so a mirror changes the route and never what
//! the answer must hash to. URLs are bytes. The caller folds the rules by
//! layer first (`overlay::resolve_overlay`), so `from` is unique among them.
//!
//! Proved (proofs/Kernel/Mirror.lean): `choose` returns a rule with the
//! longest `from` that starts the URL, whatever the order of the rules
//! (`MIR-1`); `rewrite` returns the URL itself when no rule matches and
//! otherwise the chosen `to`, then the rest of the URL (`MIR-2`); `route`
//! returns the digest it was given (`MIR-3`); `bearer` names a token only
//! for a URL its prefix starts, and `sent` never a token other than the one
//! the caller named (`NET-1`).
use crate::ids::Digest;
use alloc::vec::Vec;

/// Requests for a URL that starts with `from` go to `to` instead.
pub struct Rule {
    pub from: Vec<u8>,
    pub to: Vec<u8>,
}

/// What to ask for, and what the answer must hash to.
pub struct Fetch {
    pub url: Vec<u8>,
    pub sha256: Digest,
}

/// `url` starts with `prefix`.
pub fn starts(url: &[u8], prefix: &[u8]) -> bool {
    if url.len() < prefix.len() {
        return false;
    }
    let mut i = 0;
    while i < prefix.len() {
        if url[i] != prefix[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// The rule with the longest `from` that starts `url`.
pub fn choose(rules: &[Rule], url: &[u8]) -> Option<usize> {
    let mut chosen: Option<usize> = None;
    let mut i = 0;
    while i < rules.len() {
        chosen = prefer(rules, url, chosen, i);
        i += 1;
    }
    chosen
}

/// `candidate` when its rule starts `url` and has a longer `from` than the
/// rule `chosen` so far, else `chosen`.
pub fn prefer(
    rules: &[Rule],
    url: &[u8],
    chosen: Option<usize>,
    candidate: usize,
) -> Option<usize> {
    if !starts(url, &rules[candidate].from) {
        return chosen;
    }
    match chosen {
        Some(held) => {
            if rules[held].from.len() < rules[candidate].from.len() {
                Some(candidate)
            } else {
                Some(held)
            }
        }
        None => Some(candidate),
    }
}

/// The chosen rule's `to`, then the rest of `url`; `url` itself when no rule
/// matches. Once: the result is not matched again.
pub fn rewrite(rules: &[Rule], url: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    match choose(rules, url) {
        Some(index) => {
            out.extend_from_slice(&rules[index].to);
            out.extend_from_slice(&url[rules[index].from.len()..]);
        }
        None => out.extend_from_slice(url),
    }
    out
}

/// The request for a locked object: the rewritten URL, and the digest that
/// was given.
pub fn route(rules: &[Rule], url: &[u8], sha256: Digest) -> Fetch {
    Fetch {
        url: rewrite(rules, url),
        sha256,
    }
}

/// The token to send with `url`: the holder whose prefix starts it, the
/// longest when several do, else none. A holder is the prefix a token is
/// for, a whole API root; an empty one starts nothing.
pub fn bearer(holders: &[Vec<u8>], url: &[u8]) -> Option<usize> {
    let mut chosen: Option<usize> = None;
    let mut i = 0;
    while i < holders.len() {
        chosen = hold(holders, url, chosen, i);
        i += 1;
    }
    chosen
}

/// `candidate` when its prefix is not empty, starts `url` and is longer than
/// the prefix of `chosen` so far, else `chosen`.
pub fn hold(
    holders: &[Vec<u8>],
    url: &[u8],
    chosen: Option<usize>,
    candidate: usize,
) -> Option<usize> {
    if holders[candidate].is_empty() || !starts(url, &holders[candidate]) {
        return chosen;
    }
    match chosen {
        Some(held) => {
            if holders[held].len() < holders[candidate].len() {
                Some(candidate)
            } else {
                Some(held)
            }
        }
        None => Some(candidate),
    }
}

/// The token a request for `url` carries when the caller named `token`: that
/// one, and only while it is the one `bearer` gives for `url`. Asked for the
/// first URL and again for each redirect, so a redirect can lose a token and
/// never gain one.
pub fn sent(holders: &[Vec<u8>], url: &[u8], token: Option<usize>) -> Option<usize> {
    match token {
        Some(index) => match bearer(holders, url) {
            Some(found) => {
                if found == index {
                    Some(index)
                } else {
                    None
                }
            }
            None => None,
        },
        None => None,
    }
}
