//! Spec: docs/spec/store.md
//!
//! The cases of the mirror table, as examples. What holds for every input is
//! a theorem (proofs/Kernel/Mirror.lean) and is not re-tested here.
use gripsack_kernel::Digest;
use gripsack_kernel::mirror::{Fetch, Rule, choose, rewrite, route};

fn rule(from: &str, to: &str) -> Rule {
    Rule {
        from: from.as_bytes().to_vec(),
        to: to.as_bytes().to_vec(),
    }
}

#[test]
fn the_longest_prefix_rewrites_once_and_no_match_is_the_url() {
    let github = rule("https://github.com/", "https://mirror.example/github/");
    let org = rule("https://github.com/org/", "https://mirror.example/org/");
    let conda = rule(
        "https://conda.anaconda.org/",
        "https://mirror.example/conda/",
    );
    // A rule whose result another rule would match: a URL is rewritten once.
    let again = rule("https://mirror.example/", "https://elsewhere.example/");
    let url = "https://github.com/org/repo/releases/download/v1/a.tar.gz";
    for (rules, url, chosen, want) in [
        // No rule.
        (vec![], url, None, url),
        // One rule; one rule that does not match.
        (
            vec![github.clone()],
            url,
            Some(0),
            "https://mirror.example/github/org/repo/releases/download/v1/a.tar.gz",
        ),
        (vec![conda.clone()], url, None, url),
        // A longer and a shorter rule that both match, in either order.
        (
            vec![github.clone(), org.clone()],
            url,
            Some(1),
            "https://mirror.example/org/repo/releases/download/v1/a.tar.gz",
        ),
        (
            vec![org.clone(), conda.clone(), github.clone()],
            url,
            Some(0),
            "https://mirror.example/org/repo/releases/download/v1/a.tar.gz",
        ),
        // A prefix ends in `/`, so it cannot match up to the middle of a
        // path segment or of a host.
        (
            vec![org.clone()],
            "https://github.com/organ/repo",
            None,
            "https://github.com/organ/repo",
        ),
        (
            vec![github.clone()],
            "https://github.com.example/x",
            None,
            "https://github.com.example/x",
        ),
        // The URL is the prefix itself; the URL is shorter than the prefix.
        (
            vec![github.clone()],
            "https://github.com/",
            Some(0),
            "https://mirror.example/github/",
        ),
        (
            vec![github.clone()],
            "https://github.com",
            None,
            "https://github.com",
        ),
        // Once: the result is not matched again.
        (
            vec![github.clone(), again.clone()],
            url,
            Some(0),
            "https://mirror.example/github/org/repo/releases/download/v1/a.tar.gz",
        ),
    ] {
        assert_eq!(choose(&rules, url.as_bytes()), chosen, "{url} {rules:?}");
        assert_eq!(
            rewrite(&rules, url.as_bytes()),
            want.as_bytes(),
            "{url} {rules:?}"
        );
    }
}

#[test]
fn a_route_carries_the_digest_it_was_given() {
    let rules = [rule(
        "https://github.com/",
        "https://mirror.example/github/",
    )];
    let sha256 = Digest::from_bytes([7; 32]);
    assert_eq!(
        route(&rules, b"https://github.com/a", sha256),
        Fetch {
            url: b"https://mirror.example/github/a".to_vec(),
            sha256,
        }
    );
}
