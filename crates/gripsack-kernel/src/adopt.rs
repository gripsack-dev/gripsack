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
//! - `ADOPT-2`: `Overwrite` only when `current` is a `Link` or `Copy` entry,
//!   `live` is a `Node` that is not `met`, and `source` is `Other`; `CopyIn`
//!   only when `source` is `Absent`.
//! - `ADOPT-3`: `Refuse` for `Live::Absent`, `Live::Other`, `Live::Stable`
//!   without a planned entry, `Mode::Block`, and `Live::Span`.

use crate::deploy::{Entry, Live, Mode, met, private};

/// Mode requested for a newly adopted destination (`Link` by default, `Copy` with `--copy`).
pub enum Want {
    Link,
    Copy,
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
    /// The destination is a `Block`, a `Patch`, a `Seed`, `Absent`, a command, `{ tool }`, or external link.
    NotWorkspace,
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
        Want::Copy => false,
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
            if want_link(&want) && private(*perm) {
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
