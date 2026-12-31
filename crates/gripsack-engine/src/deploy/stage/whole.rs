//! Spec: docs/spec/deploy.md
//!
//! Whole-directory links (#612): the filtered source tree.

use super::super::DeployError;
use crate::port::FsRead;
use crate::store::Sha256;
use crate::store::directory::{self, Directory, Refused};
use crate::workspace;
use gripsack_manifest::names::{Glob, RelPath};
use std::io;
use std::path::Path;

/// The path-link identity of a `mode: "whole"` directory link (#612): in its
/// own hash domain so no live one-leaf file digest ever collides with it.
pub(super) fn whole_object(tree: Sha256) -> Sha256 {
    let mut bytes = b"gripsack-whole\0".to_vec();
    bytes.extend_from_slice(tree.as_bytes());
    Sha256::of(&bytes)
}

/// Read a whole-directory source tree (#612).
pub(super) fn read_whole_tree<F: FsRead>(
    fs: &F,
    workspace: &Path,
    state: &Path,
    destination: &str,
    rel: &RelPath,
    exclude: &[Glob],
    capture: bool,
) -> Result<(Sha256, Vec<directory::Entry>), DeployError> {
    let held = workspace::reach(fs, workspace)?
        .dirs
        .pop()
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    let from = Directory {
        workspace: &held,
        path: workspace,
        rel,
        exclude,
    };
    let source = rel.as_str().to_owned();
    directory::read(fs, &from, state, capture).map_err(|refused| match refused {
        Refused::Invalid(why) => DeployError::InvalidWholePath { source, why },
        Refused::Unsafe(why) => DeployError::UnsafeWholeTree { source, why },
        Refused::Inside => DeployError::Inside(destination.to_owned()),
        Refused::Special(path) => DeployError::NotAFile(format!("{source}/{path}")),
        Refused::Linked(_) => DeployError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("`{rel}` is not a real directory inside the workspace"),
        )),
        Refused::Io(error) => DeployError::Io(error),
    })
}
