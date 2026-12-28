//! Spec: docs/spec/cli.md
//!
//! Workspace discovery (`#511`, `CLI-5`): which workspace a command uses from
//! what `FsRead` observed (`ancestors` holding `gripsack.toml`, whether the
//! home workspace holds one, and where the home workspace sits among
//! `ancestors`).
//!
//! Proved (proofs/Kernel/Discover.lean): `choose` is total, home-scoped
//! commands never select a project ancestor, `HomeOrProject` prefers an
//! existing home workspace over any ancestor, and `ProjectOrHome` selects the
//! nearest ancestor holding a manifest (`CLI-5`).

/// Which of the two a workspace is. There is exactly one home workspace.
pub enum Kind {
    Project,
    Home,
}

/// Which workspace a command uses.
pub enum Scope {
    /// `shell`, `run`, `sync`, `lock`, `update`, `check`: the nearest
    /// project, else the home workspace.
    ProjectOrHome,
    /// `plan`, `apply`, `rollback`, `generations`, `status`, and every
    /// command with `--home`: the home workspace, whatever the directory.
    Home,
    /// `apply --yes`: an existing registration first, otherwise the nearest clone.
    HomeOrProject,
}

/// The workspace to use.
pub enum Choice {
    /// The directory at this position of `ancestors`.
    Ancestor(usize, Kind),
    /// The home workspace, wherever the start is.
    Home,
    /// There is none.
    Nothing,
}

/// Nearest index in `ancestors` holding a manifest, classified as `Home`
/// when it equals `home_at`, else `Project`; or `fallback` when none does.
fn nearest(ancestors: &[bool], home_at: Option<usize>, fallback: Choice) -> Choice {
    let mut i = 0;
    while i < ancestors.len() {
        if ancestors[i] {
            let kind = match home_at {
                Some(at) => {
                    if at == i {
                        Kind::Home
                    } else {
                        Kind::Project
                    }
                }
                None => Kind::Project,
            };
            return Choice::Ancestor(i, kind);
        }
        i += 1;
    }
    fallback
}

/// Choose the workspace to use from what discovery saw (`CLI-5`).
pub fn choose(scope: Scope, ancestors: &[bool], home: bool, home_at: Option<usize>) -> Choice {
    let fallback = if home { Choice::Home } else { Choice::Nothing };
    match scope {
        Scope::Home => fallback,
        Scope::HomeOrProject => {
            if home {
                Choice::Home
            } else {
                nearest(ancestors, home_at, fallback)
            }
        }
        Scope::ProjectOrHome => nearest(ancestors, home_at, fallback),
    }
}
