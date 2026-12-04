//! Spec: docs/spec/store.md
//!
//! `git:` sources, the pure part: pinned to an immutable rev; a shallow fetch
//! of the exact sha keeps it fast (works on GitHub and any server with
//! allowReachableSHA1InWant).
//!
//! The hardening of 0.63 stays here as data and checks: a rev is never an
//! option (`--upload-pack=<cmd>` is injection, not a rev), URLs and revs follow
//! `--`, object ids are hex of the right length, and `.git` is fetch machinery
//! that must be removed before sealing (pack layout differs per fetch, so it
//! would make the tree digest non-deterministic). Running git needs the
//! `Spawn` port (#501) and is the driver's work (`lock/git.rs`).

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GitError {
    #[error("invalid rev {0:?}: expected a sha or ref name")]
    InvalidRev(String),
    #[error("git returned no valid object ID")]
    NoObjectId,
}

/// The directory git creates; removed before the tree is sealed.
pub const FETCH_MACHINERY: &str = ".git";

/// A rev flows into `git fetch origin <rev>` as an argument. Shas and plain
/// ref names are alphanumerics, `_ - . /`; nothing may start with `-`.
pub fn check_rev(rev: &str) -> Result<(), GitError> {
    if rev.is_empty()
        || rev.starts_with('-')
        || !rev
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/'))
    {
        return Err(GitError::InvalidRev(rev.to_owned()));
    }
    Ok(())
}

/// The object id git printed: the first word, 40 (SHA-1) or 64 (SHA-256) hex digits.
pub fn parse_object_id(output: &[u8]) -> Result<String, GitError> {
    let text = String::from_utf8_lossy(output);
    let id = text.split_whitespace().next().unwrap_or("");
    if matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(id.to_owned())
    } else {
        Err(GitError::NoObjectId)
    }
}

/// `git` arguments; `in_dest` says whether the command runs in the checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub args: Vec<String>,
    pub in_dest: bool,
}

fn step(in_dest: bool, args: &[&str]) -> Step {
    Step {
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        in_dest,
    }
}

/// Resolve the remote's default-branch HEAD, the float resolution of a rev-less spec.
pub fn ls_remote_head(url: &str) -> Step {
    step(false, &["ls-remote", "--", url, "HEAD"])
}

/// The commands that produce a checkout of exactly `rev`, in order. The caller
/// runs them in the destination, reads `rev-parse` with [`parse_object_id`],
/// removes [`FETCH_MACHINERY`], and seals the tree.
pub fn checkout(url: &str, rev: &str) -> Result<Vec<Step>, GitError> {
    check_rev(rev)?;
    Ok(vec![
        step(true, &["init", "--quiet"]),
        step(true, &["remote", "add", "--", "origin", url]),
        step(
            true,
            &["fetch", "--quiet", "--depth", "1", "--", "origin", rev],
        ),
        step(true, &["checkout", "--quiet", "FETCH_HEAD"]),
        step(true, &["rev-parse", "--verify", "HEAD"]),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revs_that_look_like_options_are_refused() {
        for bad in [
            "",
            "--upload-pack=touch /tmp/x",
            "-x",
            "a b",
            "a;b",
            "a\nb",
            "$(x)",
        ] {
            assert!(check_rev(bad).is_err(), "{bad:?}");
        }
        for good in [
            "main",
            "v1.2.3",
            "release/0.7",
            &"a".repeat(40),
            &"0".repeat(64),
        ] {
            assert!(check_rev(good).is_ok(), "{good:?}");
        }
    }

    #[test]
    fn object_ids_are_hex_of_a_known_length() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(
            parse_object_id(format!("{sha}\tHEAD\n").as_bytes()).unwrap(),
            sha
        );
        assert_eq!(parse_object_id(b"").unwrap_err(), GitError::NoObjectId);
        assert!(parse_object_id(b"xyz HEAD").is_err());
        assert!(parse_object_id(&[b'a'; 41]).is_err());
        assert!(parse_object_id(&[b'g'; 40]).is_err());
    }

    #[test]
    fn urls_and_revs_follow_a_double_dash() {
        let steps = checkout("--evil", "main").unwrap();
        let add = &steps[1].args;
        let dashes = add.iter().position(|arg| arg == "--").unwrap();
        assert_eq!(add[dashes + 2], "--evil");
        let fetch = &steps[2].args;
        assert!(fetch.iter().position(|arg| arg == "--").unwrap() < fetch.len() - 2);
        assert_eq!(
            ls_remote_head("--evil").args,
            ["ls-remote", "--", "--evil", "HEAD"]
        );
        assert!(checkout("u", "--upload-pack=x").is_err());
    }

    #[test]
    fn every_checkout_step_runs_in_the_destination_and_ends_with_rev_parse() {
        let steps = checkout("u", "main").unwrap();
        assert!(steps.iter().all(|step| step.in_dest));
        assert_eq!(steps.last().unwrap().args[0], "rev-parse");
        assert_eq!(FETCH_MACHINERY, ".git");
    }
}
