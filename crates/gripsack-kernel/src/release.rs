//! Spec: docs/spec/deploy.md
//!
//! `grip release PATH`: a path stops being managed and keeps what it shows.
//! It is a switch like any other, to a generation without the path. What the
//! switch does there is not what leaving a path does otherwise: Gripsack's
//! link becomes the file it shows, a block loses its markers and nothing else
//! ([`crate::block::strip`]), and anything else is not looked at.
//!
//! Proved (proofs/Kernel/Release.lean, `DEP-73`): the switch changes nothing
//! at a path that is let go as it is, whatever comes to stand there; it
//! changes Gripsack's link into exactly the file it shows, and once; it takes
//! a block out of its markers only while that is the block that was found
//! (`release_keeps_live`); and what stood there before Gripsack stands there
//! again or gets a record (`release_loses_nothing`).
use crate::deploy::{Entry, Kept, Live, Mode, exactly};
use crate::ids::Digest;

/// What a released path needs.
pub enum Release {
    /// It is Gripsack's link: what it shows has to become a file.
    Materialize,
    /// It has a block with these lines: they stay, without the markers.
    Strip(Digest),
    /// Nothing: it is let go as it is.
    LetGo,
}

/// What the switch does at a released path. It is of the switch, as consent
/// is, and never a part of a generation.
pub enum Letting {
    /// Put this file where the link is.
    Shown(Kept),
    /// Take the markers off the block with these lines.
    Stripped(Digest),
    Untouched,
}

/// claim: DEP-73
pub fn decide(from: &Entry, live: &Live) -> Release {
    match live {
        Live::Stable => Release::Materialize,
        Live::Span { digest } => match from.mode {
            Mode::Block => Release::Strip(*digest),
            Mode::Link | Mode::Copy | Mode::Patch | Mode::Seed | Mode::Absent => Release::LetGo,
        },
        Live::Absent | Live::Node { .. } | Live::Other => Release::LetGo,
    }
}

/// claim: DEP-73
/// The entry the switch leaves, in place of the generation's: with the file
/// the link shows as what goes back, or with the block's lines as they were
/// found and nothing to go back. None where it has nothing to do.
pub fn leaving(from: Entry, letting: Letting) -> Option<Entry> {
    let (object, origin) = match letting {
        Letting::Untouched => return None,
        Letting::Shown(kept) => (from.object, Some(kept)),
        Letting::Stripped(digest) => (digest, None),
    };
    Some(Entry {
        mode: from.mode,
        object,
        exec: from.exec,
        private: from.private,
        origin,
        takeover: None,
    })
}

/// claim: DEP-73
/// What stood there before Gripsack and does not return: it gets a record.
pub fn forsaken(from: &Entry, live: &Live) -> Option<Kept> {
    match &from.origin {
        Some(kept) => {
            if exactly(kept, live) {
                None
            } else {
                Some(Kept {
                    object: kept.object,
                    perm: kept.perm,
                })
            }
        }
        None => None,
    }
}
