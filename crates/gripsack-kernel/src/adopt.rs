//! Spec: docs/spec/authoring.md
//!
//! Per-file adoption decision (`grip adopt PATH`, #487): decides whether a
//! live object in `$HOME` is already satisfied (`Nothing`), copied into a new
//! workspace file (`CopyIn`), written over its existing workspace source
//! (`Overwrite`), or refused (`Refuse(Why)`).
//!
//! Proved (proofs/Kernel/Adopt.lean):
//! - `ADOPT-1`: any `CopyIn` or `Overwrite` yields an entry for which
//!   `deploy::decide` returns `Nothing` or `Install` (never `Drift` or `Displace`).
//! - `ADOPT-2`: `CopyIn` only when `source` is `Absent`; `Overwrite` only when
//!   it is `Other` and the workspace file is the one the path is deployed
//!   from: an unmet `Link` or `Copy`, a planned `Seed`, or an applied `Block` or `Patch`.
//! - `ADOPT-3`: `Refuse` for `Live::Absent`, `Live::Other`, `Live::Stable`
//!   without a planned entry, a planned `Absent`, and a file without a block or
//!   without the keys where they are asked for.

use crate::deploy::{Entry, Live, Mode, met, private};

/// The mode the destination is to have: the one it is planned with, or the
/// one asked for.
pub enum Want {
    Link,
    Copy,
    Seed,
    /// The lines between Gripsack's markers.
    Block,
    /// Some keys, with the values they hold.
    Patch,
}

/// Relationship between the workspace file that would supply this destination
/// and the live object in `$HOME`.
pub enum Source {
    /// No workspace file exists at the destination's source path yet.
    Absent,
    /// The workspace file already holds the same bytes and executable bit as the live object.
    Same,
    /// The workspace file exists with different bytes or executable bit.
    Other,
}

/// Why a path cannot be adopted.
pub enum Why {
    /// Nothing stands at the path (`Live::Absent`).
    Missing,
    /// A directory, symlink, or special file stands at the path (`Live::Other`),
    /// or `Live::Stable` without a matching managed entry.
    NotAFile,
    /// The file has no permission bits for group or others (`0600`/`0700`) and
    /// `Want::Link` would publish it into the shared store (D-0037, D-0060).
    Private,
    /// The workspace already holds a different file at this path (`E0708`).
    SourceDiffers,
    /// The destination is planned in another mode than wanted, or has no one
    /// workspace file: `Absent`, a command, `{ tool }`, an external link.
    NotWorkspace,
    /// A block, or some keys, are wanted and the file has none.
    NoPart,
}

/// What `grip adopt` does for one file.
pub enum Adopt {
    /// Already satisfied: nothing to copy.
    Nothing,
    /// Copy the live file into a new workspace path (`home/P` or `home.ENV/P`).
    CopyIn,
    /// Overwrite the existing workspace source file with the live bytes.
    Overwrite,
    /// Refuse without writing anything.
    Refuse(Why),
}

fn is_link_or_copy(mode: &Mode) -> bool {
    match mode {
        Mode::Link | Mode::Copy => true,
        Mode::Block | Mode::Patch | Mode::Seed | Mode::Absent => false,
    }
}

fn want_link(want: &Want) -> bool {
    match want {
        Want::Link => true,
        Want::Copy | Want::Seed | Want::Block | Want::Patch => false,
    }
}

/// `mode` is the part of a file that is wanted: a block, or some keys.
fn is_part(mode: &Mode, want: &Want) -> bool {
    match want {
        Want::Block => match mode {
            Mode::Block => true,
            Mode::Link | Mode::Copy | Mode::Patch | Mode::Seed | Mode::Absent => false,
        },
        Want::Patch => match mode {
            Mode::Patch => true,
            Mode::Link | Mode::Copy | Mode::Block | Mode::Seed | Mode::Absent => false,
        },
        Want::Link | Want::Copy | Want::Seed => false,
    }
}

/// A file that is, or is to be, a link or a copy.
fn whole(
    planned: Option<Mode>,
    current: Option<&Entry>,
    live: &Live,
    source: Source,
    want: &Want,
) -> Adopt {
    match planned {
        Some(Mode::Block | Mode::Patch | Mode::Seed | Mode::Absent) => {
            return Adopt::Refuse(Why::NotWorkspace);
        }
        None | Some(Mode::Link | Mode::Copy) => {}
    }
    match live {
        Live::Absent => Adopt::Refuse(Why::Missing),
        Live::Other => Adopt::Refuse(Why::NotAFile),
        Live::Span { .. } => Adopt::Refuse(Why::NotWorkspace),
        Live::Stable => match planned {
            None => Adopt::Refuse(Why::NotAFile),
            Some(Mode::Block | Mode::Patch | Mode::Seed | Mode::Absent) => {
                Adopt::Refuse(Why::NotWorkspace)
            }
            Some(Mode::Link | Mode::Copy) => match current {
                Some(cur) if met(cur, live) => Adopt::Nothing,
                Some(_) | None => Adopt::Refuse(Why::NotAFile),
            },
        },
        Live::Node { perm, .. } => {
            if let Some(Mode::Link | Mode::Copy) = planned
                && let Some(cur) = current
                && met(cur, live)
            {
                return Adopt::Nothing;
            }
            if want_link(want) && private(*perm) {
                return Adopt::Refuse(Why::Private);
            }
            match source {
                Source::Same => Adopt::Nothing,
                Source::Absent => Adopt::CopyIn,
                Source::Other => match planned {
                    Some(Mode::Link | Mode::Copy) => match current {
                        Some(cur) if is_link_or_copy(&cur.mode) => Adopt::Overwrite,
                        Some(_) | None => Adopt::Refuse(Why::SourceDiffers),
                    },
                    None | Some(Mode::Block | Mode::Patch | Mode::Seed | Mode::Absent) => {
                        Adopt::Refuse(Why::SourceDiffers)
                    }
                },
            }
        }
    }
}

/// A file that is, or is to be, the program's after its first write. Its
/// entry never calls it drift, so what it holds now is a new seed. A file
/// closed to others has to say so in the manifest, which no short form does.
fn seeded(planned: Option<Mode>, live: &Live, source: Source) -> Adopt {
    let ours = match planned {
        Some(Mode::Seed) => true,
        None => false,
        Some(Mode::Link | Mode::Copy | Mode::Block | Mode::Patch | Mode::Absent) => {
            return Adopt::Refuse(Why::NotWorkspace);
        }
    };
    match live {
        Live::Absent => Adopt::Refuse(Why::Missing),
        Live::Stable | Live::Span { .. } | Live::Other => Adopt::Refuse(Why::NotAFile),
        Live::Node { perm, .. } => {
            if !ours && private(*perm) {
                return Adopt::Refuse(Why::Private);
            }
            match source {
                Source::Same => Adopt::Nothing,
                Source::Absent => Adopt::CopyIn,
                Source::Other => {
                    if ours {
                        Adopt::Overwrite
                    } else {
                        Adopt::Refuse(Why::SourceDiffers)
                    }
                }
            }
        }
    }
}

/// The lines between Gripsack's markers, or some keys, in a file of the
/// user's. A workspace file with other ones gives way only when they are the
/// ones that were applied: else nobody can say which are the newer.
fn part(
    planned: Option<Mode>,
    current: Option<&Entry>,
    live: &Live,
    source: Source,
    want: &Want,
) -> Adopt {
    let applied = match planned {
        None => false,
        Some(mode) => {
            if !is_part(&mode, want) {
                return Adopt::Refuse(Why::NotWorkspace);
            }
            match current {
                Some(current) => is_part(&current.mode, want),
                None => false,
            }
        }
    };
    match live {
        Live::Absent => Adopt::Refuse(Why::Missing),
        Live::Stable | Live::Other => Adopt::Refuse(Why::NotAFile),
        Live::Node { .. } => Adopt::Refuse(Why::NoPart),
        Live::Span { .. } => match source {
            Source::Same => Adopt::Nothing,
            Source::Absent => Adopt::CopyIn,
            Source::Other => {
                if applied {
                    Adopt::Overwrite
                } else {
                    Adopt::Refuse(Why::SourceDiffers)
                }
            }
        },
    }
}

/// claim: ADOPT-1
/// claim: ADOPT-2
/// claim: ADOPT-3
/// Pure per-file decision for `grip adopt PATH`.
pub fn decide(
    planned: Option<Mode>,
    current: Option<&Entry>,
    live: &Live,
    source: Source,
    want: Want,
) -> Adopt {
    match want {
        Want::Link | Want::Copy => whole(planned, current, live, source, &want),
        Want::Seed => seeded(planned, live, source),
        Want::Block | Want::Patch => part(planned, current, live, source, &want),
    }
}
