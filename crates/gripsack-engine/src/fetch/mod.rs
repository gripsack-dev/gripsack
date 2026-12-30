//! Spec: docs/spec/store.md
//!
//! Fetching: [`fetch`] brings what the lock names into the store, through a
//! verified download ([`download`]), hardened unpacking through the `Fs`
//! port ([`unpack`]) and the store's seal and publish. Beside it: ELF facts,
//! the pure part of a `git:` source and the Conda helper protocol.

pub mod bearer;
pub mod checkout;
pub mod conda;
pub mod download;
pub mod elf;
pub mod git;
pub mod github;
pub mod limits;
pub mod mirrors;
pub mod parts;
pub mod platform;
pub mod unpack;
pub(crate) mod workers;

use crate::port::{Fs, Net, NetLimits, Spool};
use crate::store::{Area, Home, Sha256, StoreError, object};
use download::Fetch;
use gripsack_kernel::mirror::Rule;
use limits::FetchLimits;
use std::io;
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
    /// The download mirrors of this machine: a request and each redirect
    /// it leads to are routed by them (docs/spec/store.md, D-0081).
    pub mirrors: &'a [Rule],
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
    fetch_stripped(request, 0, tree, caps, Default::default())
}

/// [`fetch`] for a tree the lock records with `strip`: after unpacking,
/// `strip` leading directories are dropped, so the tree that is digested
/// and published is the one the lock's `tree` names (docs/spec/store.md,
/// "Strip"). `strip` is 0 or 1 (docs/spec/select.md); an archive that is
/// not one top-level directory cannot be stripped and is refused.
pub fn fetch_stripped<F: Fs, N: Net, P: Spool>(
    request: &Fetch,
    strip: u32,
    tree: Option<&Sha256>,
    caps: &FetchCaps<'_, F, N, P>,
    task: crate::progress::Task<'_>,
) -> Result<Sha256, StoreError> {
    if let Some(tree) = tree
        && object::present(tree, Area::Shared, caps.home, caps.fs)?
    {
        return Ok(*tree);
    }
    let sealed = fresh_tree(request, strip, tree, caps, task)?;
    object::publish(sealed, Area::Shared, caps.home, caps.fs)
}

/// Fetch and verify fresh bytes without treating an existing published name
/// as a cache hit. Publication (or repair by exchange) belongs to the caller.
pub(crate) fn fresh_tree<F: Fs, N: Net, P: Spool>(
    request: &Fetch,
    strip: u32,
    tree: Option<&Sha256>,
    caps: &FetchCaps<'_, F, N, P>,
    task: crate::progress::Task<'_>,
) -> Result<object::Sealed<F::Dir>, StoreError> {
    let bounds = NetLimits {
        bytes: caps.limits.download_bytes.get(),
        time: caps.time,
    };
    let body = task.during("download", || {
        download::download(caps.net, request, caps.mirrors, bounds)
    })?;
    seal_body(body, request, strip, tree, caps, task)
}

/// Unpack, hoist, hash in-flight, verify against `tree`, and harden `body`
/// into a staged tree without yet publishing it into `store/` (`#860`).
pub(crate) fn prepare_body<F: Fs, N: Net, P: Spool>(
    mut body: N::Body,
    request: &Fetch,
    strip: u32,
    tree: Option<&Sha256>,
    caps: &FetchCaps<'_, F, N, P>,
    task: crate::progress::Task<'_>,
) -> Result<(object::Staged<F::Dir>, Sha256), StoreError> {
    let staged = object::stage(caps.home, caps.fs)?;
    let name = request.name();
    let limits = caps.limits;
    let recorded = match task.during("unpack", || {
        unpack::unpack_recorded(caps.fs, staged.root(), caps.spool, &mut body, name, limits)
    }) {
        Ok((_, entries)) => entries,
        Err(error) => {
            object::abandon(staged, caps.home, caps.fs);
            return Err(error.into());
        }
    };
    let (staged, recorded) = match strip {
        0 => (staged, Some(recorded)),
        1 => (
            object::hoist(staged, caps.home, caps.fs)?,
            unpack::strip_one(recorded),
        ),
        more => {
            object::abandon(staged, caps.home, caps.fs);
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("strip is 0 or 1, and the lock has {more}"),
            )
            .into());
        }
    };
    let digest = match recorded {
        Some(entries) => crate::store::tree::digest_of(entries),
        None => match crate::store::tree::digest(caps.fs, staged.root()) {
            Ok(digest) => digest,
            Err(error) => {
                object::abandon(staged, caps.home, caps.fs);
                return Err(error.into());
            }
        },
    };
    object::harden_staged(staged, digest, tree, caps.home, caps.fs)
        .map_err(|error| error.through(request.via()))
}

fn seal_body<F: Fs, N: Net, P: Spool>(
    body: N::Body,
    request: &Fetch,
    strip: u32,
    tree: Option<&Sha256>,
    caps: &FetchCaps<'_, F, N, P>,
    task: crate::progress::Task<'_>,
) -> Result<object::Sealed<F::Dir>, StoreError> {
    let (staged, digest) = prepare_body(body, request, strip, tree, caps, task)?;
    Ok(object::seal_hardened(staged, digest))
}
