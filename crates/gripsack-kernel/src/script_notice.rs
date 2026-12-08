//! Spec: docs/spec/store.md
//!
//! Reporting scripts found during a Conda solve. Equal archive bytes are
//! already evidence of equal scripts. A changed archive with a prior pin
//! needs a comparison, not an automatic warning about a transitive package.

/// Evidence about this package's scripts relative to this tool's old lock.
pub enum Evidence {
    Identical,
    OtherOrUnknown,
    ChangedArchive,
}

/// The next action for a package with scripts (never a request to run one).
pub enum Notice {
    Quiet,
    Report,
    Compare,
}

/// A named package always speaks; a dependency needs evidence of sameness
/// before it can be silent. Comparison yields Identical or OtherOrUnknown.
pub fn decide(named: bool, prior: Evidence) -> Notice {
    if named {
        return Notice::Report;
    }
    match prior {
        Evidence::Identical => Notice::Quiet,
        Evidence::OtherOrUnknown => Notice::Report,
        Evidence::ChangedArchive => Notice::Compare,
    }
}
