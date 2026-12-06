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
use crate::fetch::unpack;
use crate::port::{Fs, Name, Spawn, Spool};
use crate::store::object::{self, Hashed, Staged};
use crate::store::{Area, Home, Sha256, StoreError};
use std::io::{self, Cursor};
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

/// An archive whose bytes hashed to the digest the lock names. Only
/// [`verified`] builds one.
struct Verified {
    hashed: Hashed,
    bytes: Vec<u8>,
}

/// The file the helper wrote for `fetch` in `dir`, when its bytes are the
/// ones the lock names (`E0301` otherwise).
fn verified<F: Fs>(fs: &F, dir: &F::Dir, fetch: &Fetch) -> Result<Verified, PackageError> {
    let name = Name::new(fetch.sha256().to_string()).map_err(io::Error::from)?;
    let bytes = match fs.read(dir, &name) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(PackageError::Missing {
                url: fetch.url().to_owned(),
            });
        }
        Err(error) => return Err(error.into()),
    };
    let hashed = Hashed::of(&bytes);
    if hashed.digest() != fetch.sha256() {
        return Err(StoreError::DownloadDigest {
            url: fetch.url().to_owned(),
            expected: fetch.sha256(),
            actual: hashed.digest(),
            via: fetch.via().cloned().map(Box::new),
        }
        .into());
    }
    Ok(Verified { hashed, bytes })
}

/// Extract one verified archive into its Package object.
fn extract<F: Fs, S: ?Sized, P: Spool>(
    archive: Verified,
    fetch: &Fetch,
    caps: &PackageCaps<'_, F, S, P>,
) -> Result<Package, PackageError> {
    let staged = object::stage(caps.home, caps.fs)?;
    let unpacked = unpack::unpack_conda(
        caps.fs,
        staged.root(),
        caps.spool,
        &mut Cursor::new(archive.bytes),
        &bare_name(fetch.url()),
        caps.limits,
    );
    if let Err(error) = unpacked {
        object::abandon(staged, caps.home, caps.fs);
        return Err(StoreError::from(error).into());
    }
    let sealed = object::seal(staged, None, caps.home, caps.fs)?;
    let tree = object::publish_package(sealed, &archive.hashed, caps.home, caps.fs)?;
    Ok(Package {
        archive: archive.hashed.digest(),
        tree,
    })
}

/// Hash what the helper wrote into `downloads`, all of it before anything
/// is extracted, then extract each archive.
fn admit<F: Fs, S: ?Sized, P: Spool>(
    wanted: &[Fetch],
    downloads: &Staged<F::Dir>,
    caps: &PackageCaps<'_, F, S, P>,
) -> Result<Vec<Package>, PackageError> {
    let mut made = Vec::with_capacity(wanted.len());
    for fetch in wanted {
        // One archive in memory at a time (`FsRead` reads a file whole).
        let archive = verified(caps.fs, downloads.root(), fetch)?;
        made.push(extract(archive, fetch, caps)?);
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
