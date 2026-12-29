//! Spec: docs/spec/store.md
//!
//! The download mirrors of a machine (docs/spec/store.md, "Download
//! mirrors"): the rules of the home's current generation, as the kernel's
//! `mirror::Rule`, and which of them routed a request, so a diagnostic can
//! name it. Which rule applies and what the URL becomes is
//! `gripsack_kernel::mirror` (`MIR-1`, `MIR-2`); nothing here decides it
//! again.

use crate::deploy::{self, DeployError};
use crate::port::FsRead;
use gripsack_kernel::mirror::{self, Rule};
use std::fmt;
use std::path::Path;

/// The rule that routed a request: the upstream prefix and the mirror's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Via {
    pub from: String,
    pub to: String,
}

impl fmt::Display for Via {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the mirror rule `\"{}\" = \"{}\"`", self.from, self.to)
    }
}

/// `, asked through the mirror rule …` after a message, or nothing for a
/// request no rule routed.
#[derive(Debug, Clone, Copy)]
pub struct Through<'a>(pub Option<&'a Via>);

impl fmt::Display for Through<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(via) => write!(f, ", asked through {via}"),
            None => Ok(()),
        }
    }
}

/// The kernel's rules from `(from, to)` pairs, as a generation records them
/// and a home plan folds them.
pub fn rules<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<Rule> {
    pairs
        .into_iter()
        .map(|(from, to)| Rule {
            from: from.as_bytes().to_vec(),
            to: to.as_bytes().to_vec(),
        })
        .collect()
}

/// The rule `mirror::choose` takes for `url`, when one does.
#[tauten::pure]
pub fn via(rules: &[Rule], url: &str) -> Option<Via> {
    let rule = rules.get(mirror::choose(rules, url.as_bytes())?)?;
    Some(Via {
        from: String::from_utf8_lossy(&rule.from).into_owned(),
        to: String::from_utf8_lossy(&rule.to).into_owned(),
    })
}

/// `url` as the rules route it: rewritten once by the rule with the
/// longest prefix, or as it is (`mirror::rewrite`).
#[tauten::pure]
pub fn routed(rules: &[Rule], url: &str) -> String {
    String::from_utf8(mirror::rewrite(rules, url.as_bytes())).unwrap_or_else(|_| url.to_owned())
}

/// The mirrors of this machine: those of the home's current generation, or
/// of the generation a pending convergence goes to. None without a state
/// directory or a generation. Read without writing anything.
///
/// # Errors
///
/// `E0509` when the state directory or the manifest cannot be read.
pub fn machine<F: FsRead>(fs: &F, state: &Path) -> Result<Vec<Rule>, DeployError> {
    Ok(match deploy::current(fs, state)? {
        Some((_, generation)) => rules(
            generation
                .mirrors
                .iter()
                .map(|(from, to)| (from.as_str(), to.as_str())),
        ),
        None => Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rule_named_is_the_one_the_kernel_chooses() {
        let rules = rules([
            ("https://github.com/", "https://mirror.corp.example/github/"),
            (
                "https://github.com/acme/",
                "https://mirror.corp.example/acme/",
            ),
        ]);
        let url = "https://github.com/acme/tool/releases/download/v1/tool.tar.gz";
        let named = via(&rules, url).unwrap();
        assert_eq!(named.to, "https://mirror.corp.example/acme/");
        assert_eq!(
            routed(&rules, url),
            "https://mirror.corp.example/acme/tool/releases/download/v1/tool.tar.gz"
        );
        assert_eq!(
            Through(Some(&named)).to_string(),
            ", asked through the mirror rule `\"https://github.com/acme/\" = \"https://mirror.corp.example/acme/\"`"
        );
        assert_eq!(via(&rules, "https://example.org/x"), None);
        assert_eq!(Through(None).to_string(), "");
    }
}
