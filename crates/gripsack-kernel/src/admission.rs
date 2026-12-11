//! Spec: docs/spec/store.md
//!
//! Whether a home object must be staged: the store already holds it when an
//! object of the same area is there under the same tree digest
//! (RFC 2026-12-11-apply-barriers, step 1; #650).

use crate::ids::Digest;

/// What looking up the wanted name found.
pub enum Lookup {
    /// No object under that name.
    Miss,
    /// An object, in `private/` or not, named by its tree digest.
    Held { private: bool, digest: Digest },
}

pub enum Admit {
    /// The object is there: name it without staging it again.
    Reuse,
    /// Stage, seal and publish it.
    Stage,
}

/// claim: STORE-20
/// Reuse exactly when the object found is in the wanted area under the
/// wanted digest; anything else is staged.
pub fn decide(private: bool, digest: &Digest, found: &Lookup) -> Admit {
    match found {
        Lookup::Miss => Admit::Stage,
        Lookup::Held {
            private: held,
            digest: tree,
        } => {
            if *held == private && digest.same(tree) {
                Admit::Reuse
            } else {
                Admit::Stage
            }
        }
    }
}
