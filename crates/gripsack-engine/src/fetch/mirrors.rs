//! Spec: docs/spec/store.md
//!
//! The download mirrors of a machine (docs/spec/store.md, "Download
//! mirrors") as the kernel's `mirror::Rule`, and which of them routed a
//! request, so a diagnostic can name it. The rules are those of the home's
//! current generation (`deploy::machine_mirrors`). Which rule applies and what the URL becomes is
//! `gripsack_kernel::mirror` (`MIR-1`, `MIR-2`); nothing here decides it
//! again.

pub use crate::store::via::{Through, Via};

use gripsack_kernel::mirror::{self, Rule};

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
