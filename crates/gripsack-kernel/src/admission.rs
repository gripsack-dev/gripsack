//! Spec: docs/spec/store.md
//! Experimental decision proposed in #650. No production caller.

/// Identity used for an area-specific lookup. The host binds it to the
/// entry name, kind, contents or link target, and executable bit.
pub enum Identity {
    Unobserved,
    Hashed,
    Indexed { same_metadata: bool, racy: bool },
}

pub enum Command {
    HashSource,
    Stage,
    Reuse,
}

/// `present` describes a store lookup of this exact identity under the
/// required area, with the store lock held and the root mode repaired.
pub fn decide(identity: Identity, present: bool) -> Command {
    let trusted = match identity {
        Identity::Unobserved => false,
        Identity::Hashed => true,
        Identity::Indexed {
            same_metadata,
            racy,
        } => same_metadata && !racy,
    };
    if !trusted {
        Command::HashSource
    } else if present {
        Command::Reuse
    } else {
        Command::Stage
    }
}
