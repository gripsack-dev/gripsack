//! Spec: docs/spec/store.md
//!
//! The mirror rule that routed a request, as a failure names it
//! (docs/spec/store.md, "Download mirrors").

use std::fmt;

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
