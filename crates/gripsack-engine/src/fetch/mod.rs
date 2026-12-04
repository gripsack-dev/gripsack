//! Spec: docs/spec/store.md
//!
//! Fetching: [`fetch`] brings what the lock names into the store, through a
//! verified download ([`download`]), hardened unpacking through the `Fs`
//! port ([`unpack`]) and the store's seal and publish. Beside it: ELF facts,
//! the pure part of a `git:` source and the Conda helper protocol.

pub mod archive_root;
pub mod bearer;
pub mod conda;
pub mod download;
pub mod elf;
pub mod git;
pub mod limits;
pub mod platform;
pub mod unpack;

use crate::port::{Fs, Net, NetLimits, Spool};
use crate::store::{Home, Sha256, StoreError, object};
use download::Fetch;
use limits::FetchLimits;
use std::time::Duration;

/// What a fetch may use: the ports, the opened state directory and the
/// bounds of one download.
#[derive(Debug)]
pub struct FetchCaps<'a, F: Fs, N, P> {
    pub fs: &'a F,
    pub net: &'a N,
    pub spool: &'a P,
    pub home: &'a Home<F::Dir>,
    pub limits: FetchLimits,
    /// The time one download may take, retries included.
    pub time: Duration,
}

/// Bring the tree `request` names into the store and return its digest.
///
/// download ─► hash ─► compare with the lock ─► unpack into `staging/` ─►
/// tree digest ─► compare with the lock ─► modes ─► sync ─► rename into
/// `store/`. `tree` is the lock's tree digest, absent while locking. With
/// it, an object the store already holds is the answer and nothing is
/// requested. A body with another digest is never unpacked (`E0301`), and a
/// tree with another digest is never published (`E0302`).
pub fn fetch<F: Fs, N: Net, P: Spool>(
    request: &Fetch,
    tree: Option<&Sha256>,
    caps: &FetchCaps<'_, F, N, P>,
) -> Result<Sha256, StoreError> {
    if let Some(tree) = tree
        && object::present(tree, caps.home, caps.fs)?
    {
        return Ok(*tree);
    }
    let bounds = NetLimits {
        bytes: caps.limits.download_bytes.get(),
        time: caps.time,
    };
    let mut body = download::download(caps.net, request, bounds)?;
    let staged = object::stage(caps.home, caps.fs)?;
    let name = download::bare_name(request.url());
    let limits = caps.limits;
    if let Err(error) = unpack::unpack(caps.fs, staged.root(), caps.spool, &mut body, &name, limits)
    {
        object::abandon(staged, caps.home, caps.fs);
        return Err(error.into());
    }
    let sealed = object::seal(staged, tree, caps.home, caps.fs)?;
    object::publish(sealed, caps.home, caps.fs)
}
