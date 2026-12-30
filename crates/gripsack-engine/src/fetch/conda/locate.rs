//! Spec: docs/spec/store.md
//!
//! Where the Conda helper is on this machine. It is not installed with
//! `grip`: the first Conda solve or download fetches the release's helper
//! from its release assets, by the URL this version names and the SHA-256
//! it pins (`pins.rs`), and keeps it in the store as the tree of that one
//! file, so it is fetched once per release and found again without the
//! network. `GRIPSACK_CONDA_HELPER` names a helper of the user's instead:
//! one placed by hand on a machine without access to the release, or the
//! one a development build was built with. Which bytes may run is the
//! adapter's to check (`gripsack-host::proc::conda`): a release runs only
//! the pinned helper, wherever it is.

use super::AssetTarget;
use super::pins::{CONDA_SHA256, CONDA_VERSION};
use crate::fetch::download::Fetch;
use crate::fetch::{FetchCaps, fetch_stripped};
use crate::port::{Fs, Host, Net, Spool};
use crate::store::tree::{self, Entry, Node};
use crate::store::{Sha256, StoreError};
use gripsack_kernel::mirror::Rule;
use std::path::{Path, PathBuf};

/// The variable that names a helper of the user's.
pub const VARIABLE: &str = "GRIPSACK_CONDA_HELPER";
/// Where the releases of Gripsack keep their assets.
pub const RELEASES: &str = "https://github.com/gripsack-dev/gripsack/releases/download";
/// The one platform a helper is pinned for.
const TARGET: AssetTarget = AssetTarget::LinuxX86_64Musl;

#[derive(Debug, thiserror::Error)]
pub enum LocateError {
    #[error("`{VARIABLE}` is `{}`, which is not an absolute path", .0.display())]
    Relative(PathBuf),
    #[error("this build of grip pins no Conda helper for {}", TARGET.triple())]
    Unpinned,
    #[error("the Conda helper of this release cannot be fetched from `{url}`: {source}")]
    Fetch {
        url: String,
        #[source]
        source: StoreError,
    },
}

impl LocateError {
    /// The diagnostic's code in docs/spec/cli.md: the helper cannot be run.
    pub fn code(&self) -> &'static str {
        "E0307"
    }
}

/// The release asset of the helper of this version.
pub fn asset_name() -> String {
    format!("gripsack-conda-{CONDA_VERSION}-{}", TARGET.triple())
}

/// The upstream URL of the helper of this version.
#[tauten::pure]
pub fn asset_url() -> String {
    format!("{RELEASES}/core-v{CONDA_VERSION}/{}", asset_name())
}

/// The SHA-256 the helper of this release must have.
pub fn pinned() -> Option<Sha256> {
    CONDA_SHA256
        .iter()
        .find(|(target, _)| *target == TARGET)
        .and_then(|(_, digest)| Sha256::from_hex(digest))
}

/// The tree the helper is kept as: the one executable file named by its
/// asset, with the pinned bytes. Known before anything is downloaded, since
/// a tree digest holds a file's digest and not its bytes.
#[tauten::pure]
pub fn tree_of(pin: Sha256) -> Sha256 {
    tree::digest_of(vec![Entry {
        path: asset_name().into_bytes(),
        node: Node::File {
            executable: true,
            content: pin,
        },
    }])
}

/// The path of the helper to start: the one `GRIPSACK_CONDA_HELPER` names,
/// else the pinned helper in the store, fetched through the mirrors when
/// the store does not hold it. `state` is the path of the state directory,
/// whose `store/` `caps.home` holds.
///
/// # Errors
///
/// `E0307`: the variable is not an absolute path, the build pins nothing,
/// or the helper cannot be fetched or is not the pinned one.
pub fn locate<F: Fs, N: Net, P: Spool>(
    host: &Host,
    state: &Path,
    mirrors: &[Rule],
    caps: &FetchCaps<'_, F, N, P>,
    task: crate::progress::Task<'_>,
) -> Result<PathBuf, LocateError> {
    if let Some(named) = host.var(VARIABLE).filter(|value| !value.is_empty()) {
        let named = PathBuf::from(named);
        return if named.is_absolute() {
            Ok(named)
        } else {
            Err(LocateError::Relative(named))
        };
    }
    let pin = pinned().ok_or(LocateError::Unpinned)?;
    let upstream = asset_url();
    let request = Fetch::direct(upstream.as_str(), pin).through(mirrors);
    let tree = fetch_stripped(&request, 0, Some(&tree_of(pin)), caps, task).map_err(|source| {
        LocateError::Fetch {
            url: request.url().to_owned(),
            source,
        }
    })?;
    Ok(state
        .join("store")
        .join(tree.to_string())
        .join(asset_name()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_asset_is_the_one_scripts_release_py_publishes() {
        assert_eq!(
            asset_url(),
            format!(
                "https://github.com/gripsack-dev/gripsack/releases/download/core-v{CONDA_VERSION}/gripsack-conda-{CONDA_VERSION}-x86_64-unknown-linux-musl"
            )
        );
        assert!(pinned().is_some());
    }

    #[test]
    fn the_tree_follows_the_pin() {
        let one = tree_of(Sha256::of(b"one"));
        assert_ne!(one, tree_of(Sha256::of(b"two")));
        assert_ne!(one, Sha256::of(b"one"));
    }
}
