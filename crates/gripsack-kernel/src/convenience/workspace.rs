//! Spec: docs/spec/architecture.md
//!
//! Conveniences of discovery, admission, mirrors and overlays.

use crate::discover::{Choice, Kind as WorkspaceKind, Scope};
use crate::env_admit::{HostCaps, HostNeeds, Missing};
use crate::ids::{CmdId, DestId};
use crate::mirror::{Fetch, Rule};
use crate::overlay::{EntryKind, OverlayClaim, OverlayError, ResolvedEntry};
use core::{cmp::Ordering, fmt, hash};

impl Clone for Rule {
    fn clone(&self) -> Self {
        Self {
            from: self.from.clone(),
            to: self.to.clone(),
        }
    }
}

impl fmt::Debug for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Rule")
            .field("from", &alloc::string::String::from_utf8_lossy(&self.from))
            .field("to", &alloc::string::String::from_utf8_lossy(&self.to))
            .finish()
    }
}

impl fmt::Debug for Fetch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Fetch")
            .field("url", &alloc::string::String::from_utf8_lossy(&self.url))
            .field("sha256", &self.sha256)
            .finish()
    }
}

numeric_order!(DestId, CmdId);

impl PartialEq for WorkspaceKind {
    fn eq(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (WorkspaceKind::Project, WorkspaceKind::Project)
                | (WorkspaceKind::Home, WorkspaceKind::Home)
        )
    }
}

impl Eq for WorkspaceKind {}

impl fmt::Debug for WorkspaceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WorkspaceKind::Project => f.write_str("Project"),
            WorkspaceKind::Home => f.write_str("Home"),
        }
    }
}

impl PartialEq for Scope {
    fn eq(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Scope::ProjectOrHome, Scope::ProjectOrHome)
                | (Scope::Home, Scope::Home)
                | (Scope::HomeOrProject, Scope::HomeOrProject)
        )
    }
}

impl Eq for Scope {}

impl fmt::Debug for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Scope::ProjectOrHome => f.write_str("ProjectOrHome"),
            Scope::Home => f.write_str("Home"),
            Scope::HomeOrProject => f.write_str("HomeOrProject"),
        }
    }
}

impl PartialEq for Choice {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Choice::Ancestor(a, ka), Choice::Ancestor(b, kb)) => a == b && ka == kb,
            (Choice::Home, Choice::Home) | (Choice::Nothing, Choice::Nothing) => true,
            (Choice::Ancestor(..), _) | (Choice::Home, _) | (Choice::Nothing, _) => false,
        }
    }
}

impl Eq for Choice {}

impl fmt::Debug for Choice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Choice::Ancestor(i, k) => write!(f, "Ancestor({i}, {k:?})"),
            Choice::Home => f.write_str("Home"),
            Choice::Nothing => f.write_str("Nothing"),
        }
    }
}

impl PartialEq for EntryKind {
    fn eq(&self, other: &Self) -> bool {
        crate::overlay::same_kind(self, other)
    }
}

impl Eq for EntryKind {}

impl fmt::Debug for EntryKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EntryKind::TreeLeaf => f.write_str("TreeLeaf"),
            EntryKind::FileRule { whole_dir } => {
                write!(f, "FileRule {{ whole_dir: {whole_dir} }}")
            }
            EntryKind::Command => f.write_str("Command"),
            EntryKind::Part => f.write_str("Part"),
            EntryKind::Scalar => f.write_str("Scalar"),
        }
    }
}

impl PartialEq for OverlayError {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                OverlayError::PathClash {
                    first: a1,
                    second: a2,
                },
                OverlayError::PathClash {
                    first: b1,
                    second: b2,
                },
            ) => a1 == b1 && a2 == b2,
            (
                OverlayError::HiddenLeaf { leaf: a1, rule: a2 },
                OverlayError::HiddenLeaf { leaf: b1, rule: b2 },
            ) => a1 == b1 && a2 == b2,
            (OverlayError::PathClash { .. }, OverlayError::HiddenLeaf { .. })
            | (OverlayError::HiddenLeaf { .. }, OverlayError::PathClash { .. }) => false,
        }
    }
}

impl Eq for OverlayError {}

impl fmt::Debug for OverlayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OverlayError::PathClash { first, second } => {
                write!(f, "PathClash {{ first: {first}, second: {second} }}")
            }
            OverlayError::HiddenLeaf { leaf, rule } => {
                write!(f, "HiddenLeaf {{ leaf: {leaf}, rule: {rule} }}")
            }
        }
    }
}

impl Clone for OverlayClaim {
    fn clone(&self) -> Self {
        Self {
            path: self.path.clone(),
            case_key: self.case_key.clone(),
            layer: self.layer,
            kind: self.kind,
            payload: self.payload,
        }
    }
}

impl PartialEq for OverlayClaim {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
            && self.case_key == other.case_key
            && self.layer == other.layer
            && self.kind == other.kind
            && self.payload == other.payload
    }
}

impl Eq for OverlayClaim {}

impl fmt::Debug for OverlayClaim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OverlayClaim")
            .field("path", &self.path)
            .field("case_key", &self.case_key)
            .field("layer", &self.layer)
            .field("kind", &self.kind)
            .field("payload", &self.payload)
            .finish()
    }
}

impl Clone for ResolvedEntry {
    fn clone(&self) -> Self {
        Self {
            path: self.path.clone(),
            case_key: self.case_key.clone(),
            layer: self.layer,
            kind: self.kind,
            payload: self.payload,
        }
    }
}

impl PartialEq for ResolvedEntry {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
            && self.case_key == other.case_key
            && self.layer == other.layer
            && self.kind == other.kind
            && self.payload == other.payload
    }
}

impl Eq for ResolvedEntry {}

impl fmt::Debug for ResolvedEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedEntry")
            .field("path", &self.path)
            .field("case_key", &self.case_key)
            .field("layer", &self.layer)
            .field("kind", &self.kind)
            .field("payload", &self.payload)
            .finish()
    }
}

impl Clone for HostNeeds {
    fn clone(&self) -> Self {
        Self {
            glibc: self.glibc.clone(),
            libraries: self.libraries.clone(),
        }
    }
}

impl PartialEq for HostNeeds {
    fn eq(&self, other: &Self) -> bool {
        self.glibc == other.glibc && self.libraries == other.libraries
    }
}

impl Eq for HostNeeds {}

impl fmt::Debug for HostNeeds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostNeeds")
            .field("glibc", &self.glibc)
            .field("libraries", &self.libraries)
            .finish()
    }
}

impl Clone for HostCaps {
    fn clone(&self) -> Self {
        Self {
            glibc: self.glibc.clone(),
            libraries: self.libraries.clone(),
        }
    }
}

impl PartialEq for HostCaps {
    fn eq(&self, other: &Self) -> bool {
        self.glibc == other.glibc && self.libraries == other.libraries
    }
}

impl Eq for HostCaps {}

impl fmt::Debug for HostCaps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostCaps")
            .field("glibc", &self.glibc)
            .field("libraries", &self.libraries)
            .finish()
    }
}

impl Clone for Missing {
    fn clone(&self) -> Self {
        match self {
            Missing::GlibcUnknown => Missing::GlibcUnknown,
            Missing::GlibcTooOld => Missing::GlibcTooOld,
            Missing::Libraries(libs) => Missing::Libraries(libs.clone()),
        }
    }
}

impl PartialEq for Missing {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Missing::GlibcUnknown, Missing::GlibcUnknown)
            | (Missing::GlibcTooOld, Missing::GlibcTooOld) => true,
            (Missing::Libraries(a), Missing::Libraries(b)) => a == b,
            (Missing::GlibcUnknown, _) | (Missing::GlibcTooOld, _) | (Missing::Libraries(_), _) => {
                false
            }
        }
    }
}

impl Eq for Missing {}

impl fmt::Debug for Missing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Missing::GlibcUnknown => f.write_str("GlibcUnknown"),
            Missing::GlibcTooOld => f.write_str("GlibcTooOld"),
            Missing::Libraries(libs) => write!(f, "Libraries({libs:?})"),
        }
    }
}

copy_impls!(WorkspaceKind, Scope, Choice, EntryKind, OverlayError);
