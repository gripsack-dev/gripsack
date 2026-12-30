//! Spec: docs/spec/store.md
//!
//! Staging, sealing and publishing a tree. The three steps are three types,
//! so nothing reaches `store/` or `private/` that was not hashed here
//! (`STORE-1`): [`stage`] gives a private directory under `staging/`,
//! [`seal()`] names it by its digest, fixes its modes and syncs it, and
//! [`publish()`] renames it to `DIGEST` under the root of its [`Area`]. A
//! crash leaves debris in `staging/`, never a partial object.
//!
//! The root of an object is the one directory that gets its `0555` after it
//! has its name: a directory moves to another parent only while its owner
//! may write it. [`present`] finishes a root a crash left in between.

mod assemble;
mod batch;
mod exchange;
mod harden;
mod prefix;
mod publish;
mod seal;
mod staged;
mod sweep;

pub use assemble::{PartTree, assemble};
pub(crate) use batch::publish_beside_batch;
pub use exchange::{RepairGuard, repair_guard};
pub use publish::{name_beside, publish, publish_package, publish_prefix};
pub(crate) use seal::{harden_staged, seal_hardened, seal_prefix, seal_with_digest};
pub use seal::{seal, seal_closed};
pub use staged::{Staged, abandon, hoist, stage, stage_beside};
pub use sweep::{leftovers, sweep, unseal};

use super::tree;
use super::{Area, Home, PRIVATE, Sha256, StoreError};
use crate::port::{Fs, FsRead, Name, ObjectKind, Permissions};
use std::io;

/// Successful admitted links in this stage only, keyed by destination.
pub(crate) type Aliases =
    std::collections::BTreeMap<std::path::PathBuf, (crate::port::ObjectId, Permissions)>;

/// Where a prefix records its packages, one line each: the archive's
/// SHA-256, a space, the SHA-256 of its tree.
pub const RECORD: &str = "conda-meta/gripsack-packages";

/// Where a prefix records its own sealed tree digest (excluding this path),
/// so `doctor --store` can verify the prefix (`#709`, `STORE-24`).
pub const TREE_RECORD: &str = "conda-meta/gripsack-tree";

const FILE: Permissions = Permissions::new(0o444);

const EXECUTABLE: Permissions = Permissions::new(0o555);

const DIRECTORY: Permissions = Permissions::new(0o555);

/// A [`Staged`] whose digest was computed and whose content is read-only and
/// durable. Only [`seal()`] builds one. Linear completion (`TAU-R006`, `#856`):
/// every `Sealed` value must be published, exchanged, or explicitly abandoned.
#[tauten::must_finish]
#[derive(Debug)]
pub struct Sealed<D> {
    staged: Staged<D>,
    digest: Sha256,
}

impl<D> Sealed<D> {
    pub fn digest(&self) -> Sha256 {
        self.digest
    }

    pub(crate) fn into_staged(self) -> Staged<D> {
        self.staged
    }
}

/// The SHA-256 of bytes that were hashed in this process. Only
/// [`Hashed::of`] builds one, so a Package object cannot be named by a
/// digest somebody merely stated (`STORE-1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hashed(Sha256);

impl Hashed {
    pub fn of(bytes: &[u8]) -> Self {
        Self(Sha256::of(bytes))
    }

    /// Stream-hash an open file in bounded chunks without reading the archive
    /// whole into RAM (`#860`).
    pub fn of_file<F: FsRead>(fs: &F, file: &F::File) -> io::Result<Self> {
        Ok(Self(Sha256::of_file(fs, file)?))
    }

    pub fn digest(&self) -> Sha256 {
        self.0
    }
}

/// What the root of `area` holds under the name `digest`, for
/// `admission::decide` (#650): a directory there is that object, nothing is
/// a miss, and anything else is an error. Nothing is changed.
///
/// # Errors
///
/// What the port refuses, and `InvalidData` for a name that is not a
/// directory.
pub fn lookup<F: Fs>(
    digest: &Sha256,
    area: Area,
    home: &Home<F::Dir>,
    fs: &F,
) -> io::Result<gripsack_kernel::admission::Lookup> {
    use gripsack_kernel::admission::Lookup;
    match fs.metadata(home.root(area), &digest.name()?) {
        Ok(found) if found.kind == ObjectKind::Dir => Ok(Lookup::Held {
            private: area == Area::Private,
            digest: gripsack_kernel::Digest::from_bytes(*digest.as_bytes()),
        }),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{digest} in the store is not a directory"),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Lookup::Miss),
        Err(error) => Err(error),
    }
}

/// Whether the root of `area` holds `digest`. An object whose root a crash
/// left writable, between its rename and its `0555`, gets it here.
pub fn present<F: Fs>(
    digest: &Sha256,
    area: Area,
    home: &Home<F::Dir>,
    fs: &F,
) -> io::Result<bool> {
    let name = digest.name()?;
    let root = home.root(area);
    match fs.metadata(root, &name) {
        Ok(found) => {
            if found.permissions != DIRECTORY {
                close(fs, &fs.open_dir(root, &name)?)?;
            }
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn close<F: Fs>(fs: &F, dir: &F::Dir) -> io::Result<()> {
    fs.set_dir_mode(dir, DIRECTORY)?;
    fs.sync_dir(dir)
}

/// Whether the object `digest` of `area` still hashes to its name
/// (`doctor --store`).
pub fn verify<F: FsRead>(
    digest: &Sha256,
    area: Area,
    home: &Home<F::Dir>,
    fs: &F,
) -> io::Result<bool> {
    let root = fs.open_dir(home.root(area), &digest.name()?)?;
    Ok(tree::digest(fs, &root)? == *digest)
}

/// Whether the object `name` holds the tree `tree`: [`verify`] for an
/// object that is not named by its tree.
pub fn verify_package<F: FsRead>(
    name: &Sha256,
    tree: &Sha256,
    home: &Home<F::Dir>,
    fs: &F,
) -> io::Result<bool> {
    let root = fs.open_dir(&home.store, &name.name()?)?;
    Ok(tree::digest(fs, &root)? == *tree)
}

/// Store one file as the tree of one entry, `store/DIGEST/NAME` or
/// `private/DIGEST/NAME` by `area`: `name` is the final component of where
/// it is deployed, and its kind is executable exactly when `source` has an
/// execute bit.
pub fn put_file<F: Fs>(
    name: &Name,
    bytes: &[u8],
    source: Permissions,
    area: Area,
    home: &Home<F::Dir>,
    fs: &F,
) -> Result<Sha256, StoreError> {
    let staged = stage(home, fs)?;
    if let Err(error) = write_one(fs, &staged.root, name, bytes, source) {
        abandon(staged, home, fs);
        return Err(error.into());
    }
    publish(seal(staged, None, home, fs)?, area, home, fs)
}

fn write_one<F: Fs>(
    fs: &F,
    dir: &F::Dir,
    name: &Name,
    bytes: &[u8],
    source: Permissions,
) -> io::Result<()> {
    let mut file = fs.create_file(dir, name, Permissions::new(0o600))?;
    fs.write(&mut file, bytes)?;
    // What `seal` reads the kind from; the umask has no say.
    let executable = source.bits() & 0o111 != 0;
    fs.set_mode(
        &file,
        if executable {
            PRIVATE
        } else {
            Permissions::new(0o600)
        },
    )
}
