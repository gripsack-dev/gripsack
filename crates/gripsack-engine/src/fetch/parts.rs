//! Spec: docs/spec/store.md
//!
//! A tool made of parts (#633; docs/spec/select.md): every part is one
//! download, verified against its own digest before it is unpacked, and
//! unpacked and stripped into its own staged tree. When the kernel's
//! `parts::assemble` finds no two paths that clash, the parts are renamed
//! into one staged tree at their paths, which alone is digested, compared
//! with the lock's `tree`, sealed and published.

use super::FetchCaps;
use super::download::{self, Fetch};
use super::unpack::{self, Payload};
use crate::port::{Fs, Name, Net, NetLimits, Spool};
use crate::store::{Area, Sha256, StoreError, object};
use gripsack_kernel::parts::{self, Assembled, Part};
use std::io;
use std::os::unix::ffi::OsStrExt;

/// One part as the lock names it.
#[derive(Debug, Clone)]
pub struct PartFetch {
    /// Where it goes in the tree, as components.
    pub path: Vec<Name>,
    /// Its download, with its own digest, routed through the mirrors.
    pub fetch: Fetch,
    /// How many leading directories of its archive are dropped.
    pub strip: u32,
}

/// The kernel's decision over the part paths: whether they may share one
/// tree. Each part counts as one entry here; only the clash is asked.
pub fn clash(parts: &[PartFetch]) -> bool {
    let decided: Vec<Part> = parts
        .iter()
        .map(|part| Part {
            path: part
                .path
                .iter()
                .map(|name| name.as_os_str().as_bytes().to_vec())
                .collect(),
            entries: 1,
        })
        .collect();
    matches!(parts::assemble(&decided), Assembled::Clash(..))
}

/// Bring the tree of a tool made of parts into the store and return its
/// digest. `tree` is the lock's, absent while locking; with it, an object
/// the store already holds is the answer and nothing is requested.
///
/// # Errors
///
/// A part that does not arrive or does not match its digest (`E0301`), an
/// assembled tree that is not the lock's (`E0302`), what the port refuses.
pub fn fetch_parts<F: Fs, N: Net, P: Spool>(
    parts: &[PartFetch],
    tree: Option<&Sha256>,
    caps: &FetchCaps<'_, F, N, P>,
    task: crate::progress::Task<'_>,
) -> Result<Sha256, StoreError> {
    if let Some(tree) = tree
        && object::present(tree, Area::Shared, caps.home, caps.fs)?
    {
        return Ok(*tree);
    }
    let sealed = fresh_parts(parts, tree, caps, task)?;
    object::publish(sealed, Area::Shared, caps.home, caps.fs)
}

/// Fetch, verify, unpack and assemble every part, and seal the tree
/// against `tree`. Publication belongs to the caller.
pub(crate) fn fresh_parts<F: Fs, N: Net, P: Spool>(
    parts: &[PartFetch],
    tree: Option<&Sha256>,
    caps: &FetchCaps<'_, F, N, P>,
    task: crate::progress::Task<'_>,
) -> Result<object::Sealed<F::Dir>, StoreError> {
    if clash(parts) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the lock names parts whose paths clash",
        )
        .into());
    }
    let mut trees = Vec::new();
    for part in parts {
        match unpacked(part, caps, task) {
            Ok(tree) => trees.push(tree),
            Err(error) => {
                trees
                    .into_iter()
                    .for_each(|tree| object::abandon(tree.staged, caps.home, caps.fs));
                return Err(error);
            }
        }
    }
    let staged = object::assemble(trees, caps.home, caps.fs)?;
    object::seal(staged, tree, caps.home, caps.fs)
}

/// One part: downloaded and verified, unpacked into its own staged tree,
/// stripped.
fn unpacked<F: Fs, N: Net, P: Spool>(
    part: &PartFetch,
    caps: &FetchCaps<'_, F, N, P>,
    task: crate::progress::Task<'_>,
) -> Result<object::PartTree<F::Dir>, StoreError> {
    let bounds = NetLimits {
        bytes: caps.limits.download_bytes.get(),
        time: caps.time,
    };
    let mut body = task.during("download", || {
        download::download(caps.net, &part.fetch, caps.mirrors, bounds)
    })?;
    let staged = object::stage(caps.home, caps.fs)?;
    let payload = match task.during("unpack", || {
        unpack::unpack(
            caps.fs,
            staged.root(),
            caps.spool,
            &mut body,
            part.fetch.name(),
            caps.limits,
        )
    }) {
        Ok(payload) => payload,
        Err(error) => {
            object::abandon(staged, caps.home, caps.fs);
            return Err(error.into());
        }
    };
    let staged = match part.strip {
        0 => staged,
        1 => object::hoist(staged, caps.home, caps.fs)?,
        more => {
            object::abandon(staged, caps.home, caps.fs);
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("strip is 0 or 1, and the lock has {more} for a part"),
            )
            .into());
        }
    };
    Ok(object::PartTree {
        staged,
        path: part.path.clone(),
        bare: matches!(payload, Payload::Bare),
    })
}
