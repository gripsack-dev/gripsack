//! Spec: docs/spec/store.md
//!
//! Conda archives into the store. The helper downloads; the engine hashes
//! every file it wrote, and only bytes that hash to the digest the lock
//! names are extracted (`STORE-8`), each archive once, into the Package
//! object named by that digest (D-0007). Building a prefix from the
//! packages is #495.

use super::helper::{Helper, HelperError};
use super::records::LockedPackage;
use crate::fetch::download::{Fetch, bare_name};
use crate::fetch::limits::FetchLimits;
use crate::fetch::{unpack, workers};
use crate::port::{Fs, FsReader, Name, Spawn, Spool};
use crate::store::object::{self, Hashed, Staged};
use crate::store::{Area, Home, Sha256, StoreError, tree};
use std::io;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum PackageError {
    #[error(transparent)]
    Helper(#[from] HelperError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the Conda helper did not download {url}")]
    Missing { url: String },
}

impl PackageError {
    /// The diagnostic's code in docs/spec/cli.md.
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Self::Helper(error) => Some(error.code()),
            Self::Store(error) => error.code(),
            Self::Missing { .. } => Some("E0307"),
        }
    }
}

impl From<io::Error> for PackageError {
    fn from(error: io::Error) -> Self {
        Self::Store(error.into())
    }
}

/// What extracting Conda archives may use.
#[derive(Debug)]
pub struct PackageCaps<'a, F: Fs, S: ?Sized, P> {
    pub fs: &'a F,
    pub spool: &'a P,
    pub helper: &'a Helper<'a, S>,
    pub home: &'a Home<F::Dir>,
    /// The absolute path of the state directory's `staging/`, which
    /// `home.staging()` is: the helper is given a path, not a capability.
    pub staging: &'a Path,
    pub limits: FetchLimits,
}

/// A Package object this call made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Package {
    /// The archive's SHA-256: the object's name under `store/`.
    pub archive: Sha256,
    /// The digest of the extracted tree, to record beside the name.
    pub tree: Sha256,
}

/// Stream-verify one downloaded Conda archive via `Hashed::of_file` without
/// reading the archive whole into RAM (`#860`).
fn verify_one<F: Fs>(
    fetch: &Fetch,
    downloads: &F::Dir,
    fs: &F,
) -> Result<(Hashed, u64), PackageError> {
    let name = Name::new(fetch.sha256().to_string()).map_err(io::Error::from)?;
    let (file, meta) = match fs.open_file_with_metadata(downloads, &name) {
        Ok(opened) => opened,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(PackageError::Missing {
                url: fetch.url().to_owned(),
            });
        }
        Err(error) => return Err(error.into()),
    };
    let hashed = Hashed::of_file(fs, &file)?;
    if hashed.digest() != fetch.sha256() {
        return Err(StoreError::DownloadDigest {
            url: fetch.url().to_owned(),
            expected: fetch.sha256(),
            actual: hashed.digest(),
            via: fetch.via().cloned().map(Box::new),
        }
        .into());
    }
    Ok((hashed, meta.len))
}

struct ExtractCtx<'a, F: Fs, P: Spool> {
    fs: &'a F,
    spool: &'a P,
    home: &'a Home<F::Dir>,
    limits: FetchLimits,
}

impl<F: Fs, P: Spool> Clone for ExtractCtx<'_, F, P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<F: Fs, P: Spool> Copy for ExtractCtx<'_, F, P> {}

/// Extract, seal (using in-flight tree digesting), and publish one already
/// SHA-256-verified Conda archive from `downloads` (`#860`).
fn extract_verified<F: Fs, P: Spool>(
    fetch: &Fetch,
    hashed: Hashed,
    len: u64,
    downloads: &F::Dir,
    ctx: ExtractCtx<'_, F, P>,
) -> Result<Package, PackageError> {
    let name = Name::new(fetch.sha256().to_string()).map_err(io::Error::from)?;
    let file = ctx.fs.open_file(downloads, &name)?;
    let mut reader = FsReader::new(ctx.fs, file, len);
    let staged = object::stage(ctx.home, ctx.fs)?;
    let recorded = match unpack::unpack_conda_recorded(
        ctx.fs,
        staged.root(),
        ctx.spool,
        &mut reader,
        &bare_name(fetch.url()),
        ctx.limits,
    ) {
        Ok(entries) => entries,
        Err(error) => {
            object::abandon(staged, ctx.home, ctx.fs);
            return Err(StoreError::from(error).into());
        }
    };
    let tree_digest = tree::digest_of(recorded);
    let sealed = object::seal_with_digest(staged, tree_digest, None, ctx.home, ctx.fs)?;
    let published_tree = object::publish_package(sealed, &hashed, ctx.home, ctx.fs)?;
    Ok(Package {
        archive: hashed.digest(),
        tree: published_tree,
    })
}

/// Stream-hash downloaded Conda archives first, then extract and publish every
/// verified archive before any first mismatch in bounded parallel worker
/// windows (`STORE-8`, `#860`).
fn admit<F: Fs, S: ?Sized, P: Spool>(
    wanted: &[Fetch],
    downloads: &Staged<F::Dir>,
    caps: &PackageCaps<'_, F, S, P>,
) -> Result<Vec<Package>, PackageError> {
    let ctx = ExtractCtx {
        fs: caps.fs,
        spool: caps.spool,
        home: caps.home,
        limits: caps.limits,
    };
    let root = downloads.root();

    // Phase 1: stream-verify SHA-256 of every downloaded file in parallel.
    let (verified_prefix, first_verify_err) = verify_all(wanted, root, ctx.fs)?;

    // Phase 2: extract, seal, and publish the verified prefix in parallel.
    let made = extract_all(&verified_prefix, root, ctx)?;

    if let Some(error) = first_verify_err {
        return Err(error);
    }
    Ok(made)
}

/// The archives before the first that does not verify, and why that one does
/// not.
type Verified<'a> = (Vec<(&'a Fetch, Hashed, u64)>, Option<PackageError>);

fn verify_all<'a, F: Fs>(
    wanted: &'a [Fetch],
    root: &F::Dir,
    fs: &F,
) -> Result<Verified<'a>, PackageError> {
    let mut verified_prefix: Vec<(&Fetch, Hashed, u64)> = Vec::with_capacity(wanted.len());
    let mut first_verify_err: Option<PackageError> = None;
    for window in wanted.chunks(workers::WINDOW) {
        let checked: Vec<Result<(Hashed, u64), PackageError>> = if window.len() < 2 {
            window
                .iter()
                .map(|fetch| verify_one(fetch, root, fs))
                .collect()
        } else {
            std::thread::scope(
                |scope| -> io::Result<Vec<Result<(Hashed, u64), PackageError>>> {
                    let mut handles = Vec::with_capacity(window.len());
                    for fetch in window {
                        let worker = workers::start(scope, move || verify_one(fetch, root, fs));
                        handles.push((fetch, worker));
                    }
                    let mut out = Vec::with_capacity(window.len());
                    for (fetch, handle) in handles {
                        let res = match handle {
                            Ok(join) => join
                                .join()
                                .map_err(|_| io::Error::other("conda verify worker panicked"))?,
                            Err(_) => verify_one(fetch, root, fs),
                        };
                        out.push(res);
                    }
                    Ok(out)
                },
            )?
        };
        for (fetch, res) in window.iter().zip(checked) {
            match res {
                Ok((hashed, len)) => verified_prefix.push((fetch, hashed, len)),
                Err(error) => {
                    first_verify_err = Some(error);
                    break;
                }
            }
        }
        if first_verify_err.is_some() {
            break;
        }
    }

    Ok((verified_prefix, first_verify_err))
}

fn extract_all<F: Fs, P: Spool>(
    verified_prefix: &[(&Fetch, Hashed, u64)],
    root: &F::Dir,
    ctx: ExtractCtx<'_, F, P>,
) -> Result<Vec<Package>, PackageError> {
    let mut made = Vec::with_capacity(verified_prefix.len());
    for window in verified_prefix.chunks(workers::WINDOW) {
        let extracted: Vec<Result<Package, PackageError>> = if window.len() < 2 {
            window
                .iter()
                .map(|&(fetch, hashed, len)| extract_verified(fetch, hashed, len, root, ctx))
                .collect()
        } else {
            std::thread::scope(|scope| -> io::Result<Vec<Result<Package, PackageError>>> {
                let mut handles = Vec::with_capacity(window.len());
                for &(fetch, hashed, len) in window {
                    let worker = workers::start(scope, move || {
                        extract_verified(fetch, hashed, len, root, ctx)
                    });
                    handles.push((fetch, hashed, len, worker));
                }
                let mut out = Vec::with_capacity(window.len());
                for (fetch, hashed, len, handle) in handles {
                    let res = match handle {
                        Ok(join) => join
                            .join()
                            .map_err(|_| io::Error::other("conda package worker panicked"))?,
                        Err(_) => extract_verified(fetch, hashed, len, root, ctx),
                    };
                    out.push(res);
                }
                Ok(out)
            })?
        };
        for res in extracted {
            made.push(res?);
        }
    }

    Ok(made)
}

/// Bring the packages of a locked Conda tool into the store and return the
/// Package objects this call made, in the order of `packages`. A package
/// the store already holds is not downloaded again; when it holds them all,
/// the helper is not started. `route` is where a locked URL becomes a
/// request (`mirror::route`, `MIR-4`; `Fetch::direct` until #518).
///
/// A file whose bytes do not hash to the digest the lock names is never
/// extracted (`E0301`), whatever the helper said about it.
pub fn fetch_packages<F: Fs, S: Spawn + ?Sized, P: Spool>(
    packages: &[LockedPackage],
    attempt: u64,
    route: impl Fn(&LockedPackage) -> Fetch,
    caps: &PackageCaps<'_, F, S, P>,
    task: crate::progress::Task<'_>,
) -> Result<Vec<Package>, PackageError> {
    let mut wanted: Vec<Fetch> = Vec::new();
    for package in packages {
        let known = wanted.iter().any(|fetch| fetch.sha256() == package.sha256);
        if !known && !object::present(&package.sha256, Area::Shared, caps.home, caps.fs)? {
            wanted.push(route(package));
        }
    }
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let downloads = object::stage(caps.home, caps.fs)?;
    let directory = caps.staging.join(downloads.name().as_path());
    let bound = caps.limits.download_bytes.get();
    let result = task
        .during("download", || {
            caps.helper.download(attempt, &wanted, &directory, bound)
        })
        .map_err(PackageError::from)
        .and_then(|_advisory| task.during("unpack", || admit(&wanted, &downloads, caps)));
    object::abandon(downloads, caps.home, caps.fs);
    result
}
