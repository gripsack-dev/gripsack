//! Spec: docs/spec/store.md
//!
//! One Conda tool, from its declaration to its prefix: [`solve`] asks the
//! helper for the packages and turns the answer into the lock's `packages`;
//! [`ensure_prefix`] brings the packages the store lacks in through the
//! helper's `download`, hashing each again, and builds the tool's prefix
//! from the Package objects. With the prefix in the store nothing is asked
//! and the helper is not looked for. [`scripts`] names the activation and
//! post-link scripts of a solve (`W0308`), and [`commands`] the programs
//! the tool's own package installs in `bin/`.

use super::helper::{self, Helper, HelperError, HelperProcess, Solve};
use super::locate::{self, LocateError};
use super::package::{PackageCaps, PackageError, fetch_packages};
use super::prefix::{self, Part, PrefixCaps, PrefixError};
use super::records::{self, LockedPackage, RecordError};
use super::scripts::package_scripts;
use super::virtuals::virtual_packages;
use crate::fetch::FetchCaps;
use crate::fetch::download::Fetch;
use crate::fetch::mirrors::routed;
use crate::port::{Fs, FsRead, Host, Name, Net, NetSettings, ObjectKind, Spool};
use crate::store::{Area, Sha256, object};
use std::io;
use std::path::{Path, PathBuf};

/// Help shared by locking and fetching a Conda package that failed admission.
pub const UNSAFE_PACKAGE_HELP: &str = "this is a packaging error: report the refused entry to the channel maintainer or select a corrected package";

/// Why a Conda tool was not locked or its prefix not built.
#[derive(Debug, thiserror::Error)]
pub enum CondaError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error(transparent)]
    Helper(#[from] HelperError),
    #[error("the solve cannot be locked: {0}")]
    Records(#[from] RecordError),
    #[error(transparent)]
    Package(#[from] PackageError),
    #[error(transparent)]
    Prefix(#[from] PrefixError),
}

impl CondaError {
    /// The diagnostic's code in docs/spec/cli.md.
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Self::Locate(error) => Some(error.code()),
            Self::Helper(error) => Some(error.code()),
            Self::Records(_) => Some("E0307"),
            Self::Package(error) => error.code(),
            Self::Prefix(error) => error.code(),
        }
    }
}

impl From<io::Error> for CondaError {
    fn from(error: io::Error) -> Self {
        Self::Prefix(error.into())
    }
}

/// What a Conda tool may use.
#[derive(Debug)]
pub struct CondaCaps<'a, F: Fs, N, P> {
    /// The filesystem, the network and the store, for the helper itself,
    /// and the download mirrors: a channel, a package and the helper are
    /// asked for through them, and the lock records upstream's URLs.
    pub fetch: FetchCaps<'a, F, N, P>,
    pub task: crate::progress::Task<'a>,
    /// What starts the helper.
    pub helper: HelperProcess<'a>,
    /// `GRIPSACK_CONDA_HELPER`.
    pub host: &'a Host,
    /// The proxy and the certificates, the helper's only variables.
    pub network: &'a NetSettings,
    /// The path of the state directory: the store's path is in a rewritten
    /// file, and the helper is given paths under `staging/`.
    pub state: &'a Path,
}

impl<F: Fs, N: Net, P: Spool> CondaCaps<'_, F, N, P> {
    fn locate(&self) -> Result<PathBuf, LocateError> {
        locate::locate(
            self.host,
            self.state,
            self.fetch.mirrors,
            &self.fetch,
            self.task,
        )
    }

    fn helper_at<'h>(&'h self, program: &Path) -> Helper<'h, dyn crate::port::Spawn + 'h> {
        Helper::new(self.helper.0, program, self.network)
    }
}

/// What one tool's solve is asked for.
#[derive(Debug, Clone)]
pub struct Wanted<'a> {
    /// The tool's own package.
    pub package: &'a str,
    pub version: Option<&'a str>,
    pub with: Vec<&'a str>,
    /// The upstream URLs of the tool's channels, in priority order.
    pub channels: Vec<String>,
    /// The glibc the tool is locked for: the solve's `__glibc`.
    pub glibc: (u32, u32),
}

/// A solved tool: its packages as the lock records them, and the helper
/// that solved it, which downloads them.
#[derive(Debug)]
pub struct Solved {
    pub packages: Vec<LockedPackage>,
    pub helper: PathBuf,
}

/// Solve one tool through the helper. The request carries the channels
/// after the mirror rewrite; the lock gets upstream's URLs.
///
/// # Errors
///
/// `E0307`: the helper cannot be found or run, refuses, or answers with a
/// record that cannot be locked.
pub fn solve<F: Fs, N: Net, P: Spool>(
    wanted: &Wanted<'_>,
    caps: &CondaCaps<'_, F, N, P>,
) -> Result<Solved, CondaError> {
    let program = caps.locate()?;
    let helper = caps.helper_at(&program);
    let request = Solve {
        channels: wanted
            .channels
            .iter()
            .map(|channel| routed(caps.fetch.mirrors, channel))
            .collect(),
        specs: helper::specs(wanted.package, wanted.version, wanted.with.iter().copied()),
        virtual_packages: virtual_packages(wanted.glibc),
    };
    let cache_dir = prepare_repodata_cache(caps.fetch.fs, caps.state);
    let solved = caps.task.during("lookup", || {
        helper.solve_with_cache(1, &request, caps.state, cache_dir.as_deref())
    })?;
    let packages = records::locked(&wanted.channels, &solved, wanted.package)?;
    Ok(Solved {
        packages,
        helper: program,
    })
}

/// Ensure `$GRIPSACK_HOME/cache/conda-repodata` exists with mode `0700` (#864).
/// Strictly advisory: if the state directory is not reachable, returns `None`
/// and the helper falls back to a temporary directory.
fn prepare_repodata_cache<F: Fs>(fs: &F, state: &Path) -> Option<PathBuf> {
    let mut reached = crate::workspace::reach(fs, state).ok()?;
    let root = reached.dirs.pop()?;
    let cache = crate::store::private_dir(fs, &root, &Name::new("cache").ok()?).ok()?;
    let _repodata =
        crate::store::private_dir(fs, &cache, &Name::new("conda-repodata").ok()?).ok()?;
    Some(state.join("cache").join("conda-repodata"))
}

/// Open or create `$GRIPSACK_HOME/cache/package-trees` (`0700`) for advisory
/// archive-sha256 -> tree-sha256 caching so repeated prefix builds skip
/// re-hashing immutable cached Package objects (`#860`).
fn package_tree_cache<F: Fs>(fs: &F, state: &Path) -> Option<F::Dir> {
    let mut reached = crate::workspace::reach(fs, state).ok()?;
    let root = reached.dirs.pop()?;
    let cache = crate::store::private_dir(fs, &root, &Name::new("cache").ok()?).ok()?;
    crate::store::private_dir(fs, &cache, &Name::new("package-trees").ok()?).ok()
}

fn read_cached_tree<F: FsRead>(fs: &F, cache: &F::Dir, archive: Sha256) -> Option<Sha256> {
    let name = archive.name().ok()?;
    let bytes = fs.read(cache, &name).ok()?;
    let text = std::str::from_utf8(&bytes).ok()?.trim();
    Sha256::from_hex(text)
}

fn write_cached_tree<F: Fs>(fs: &F, cache: &F::Dir, archive: Sha256, tree: Sha256) {
    let Ok(name) = archive.name() else { return };
    if fs.metadata(cache, &name).is_ok() {
        return;
    }
    let perms = crate::port::Permissions::new(0o600);
    if let Ok(mut file) = fs.create_file(cache, &name, perms) {
        let _ = fs.write(&mut file, format!("{tree}\n").as_bytes());
    }
}

/// The `X.Y` of the solve's `python`, for `noarch: python` packages.
#[tauten::pure]
fn python(packages: &[LockedPackage]) -> Option<String> {
    let python = packages.iter().find(|package| package.name == "python")?;
    let mut parts = python.version.split('.');
    Some(format!("{}.{}", parts.next()?, parts.next()?))
}

/// Assemble and seal a fresh candidate prefix for `packages` without
/// publishing it (`#709`, `doctor --repair`). Any Package object missing from
/// the store is fetched via the helper and verified first.
pub fn rebuild_prefix<F: Fs, N: Net, P: Spool>(
    packages: &[LockedPackage],
    helper: Option<&Path>,
    caps: &CondaCaps<'_, F, N, P>,
) -> Result<object::Sealed<F::Dir>, CondaError> {
    let (fs, home) = (caps.fetch.fs, caps.fetch.home);
    let mut missing = false;
    for package in packages {
        missing |= !object::present(&package.sha256, Area::Shared, home, fs)?;
    }
    let made = if missing {
        let program = match helper {
            Some(program) => program.to_owned(),
            None => caps.locate()?,
        };
        let helper = caps.helper_at(&program);
        let staging = caps.state.join("staging");
        let package_caps = PackageCaps {
            fs,
            spool: caps.fetch.spool,
            helper: &helper,
            home,
            staging: &staging,
            limits: caps.fetch.limits,
        };
        let route = |package: &LockedPackage| {
            Fetch::direct(package.url.as_str(), package.sha256).through(caps.fetch.mirrors)
        };
        fetch_packages(packages, 1, route, &package_caps, caps.task)?
    } else {
        Vec::new()
    };
    let tree_cache = package_tree_cache(fs, caps.state);
    if let Some(cache) = &tree_cache {
        for package in &made {
            write_cached_tree(fs, cache, package.archive, package.tree);
        }
    }
    let parts: Vec<Part<'_>> = packages
        .iter()
        .map(|package| {
            let tree = made
                .iter()
                .find(|made| made.archive == package.sha256)
                .map(|made| made.tree)
                .or_else(|| {
                    tree_cache
                        .as_ref()
                        .and_then(|cache| read_cached_tree(fs, cache, package.sha256))
                });
            Part {
                name: &package.name,
                archive: package.sha256,
                tree,
            }
        })
        .collect();
    let store = caps.state.join("store");
    let prefix_caps = PrefixCaps {
        fs,
        home,
        store: &store,
    };
    Ok(caps.task.during("link", || {
        prefix::stage_candidate(&parts, python(packages).as_deref(), &prefix_caps)
    })?)
}

/// The prefix of a locked Conda tool: brought into the store and returned
/// when it is missing. A package the store lacks is downloaded by the
/// helper (at `helper`, or where [`locate::locate`] finds it), hashed again
/// and published as a Package object first. With the prefix in the store
/// the helper is neither looked for nor started.
///
/// # Errors
///
/// `E0301` for a download with other bytes than the lock names, `E0307`
/// when the helper or a package fails, the store's errors.
pub fn ensure_prefix<F: Fs, N: Net, P: Spool>(
    packages: &[LockedPackage],
    helper: Option<&Path>,
    caps: &CondaCaps<'_, F, N, P>,
) -> Result<Sha256, CondaError> {
    let (fs, home) = (caps.fetch.fs, caps.fetch.home);
    let digest = prefix::prefix_digest(packages.iter().map(|package| &package.sha256));
    if object::present(&digest, Area::Shared, home, fs)? {
        return Ok(digest);
    }
    let sealed = rebuild_prefix(packages, helper, caps)?;
    object::publish_prefix(sealed, &digest, home, fs).map_err(PrefixError::from)?;
    Ok(digest)
}

/// The script-bearing packages of this solve that warrant a warning. Old
/// pins are evidence, never a request to fetch a missing prior archive.
pub(crate) fn scripts<F: FsRead>(
    packages: &[LockedPackage],
    previous: &[gripsack_manifest::lock::Package],
    own: &str,
    with: &[gripsack_manifest::names::MatchSpec],
    fs: &F,
    store: &F::Dir,
) -> io::Result<Vec<(String, Vec<String>)>> {
    use gripsack_kernel::script_notice::{Evidence, Notice, decide};
    let prior: std::collections::BTreeMap<_, _> = previous
        .iter()
        .map(|p| (p.name.as_str(), &p.sha256))
        .collect();
    let mut found = Vec::new();
    for package in packages {
        let named = own == package.name || with.iter().any(|s| s.package() == package.name);
        let pin = prior.get(package.name.as_str());
        let evidence = match pin {
            None => Evidence::OtherOrUnknown,
            Some(digest) if digest.as_bytes() == package.sha256.as_bytes() => Evidence::Identical,
            Some(_) => Evidence::ChangedArchive,
        };
        let notice = decide(named, evidence);
        if matches!(notice, Notice::Quiet) {
            continue;
        }
        let root = fs.open_dir(store, &package.sha256.name()?)?;
        let paths = package_scripts(fs, &root)?;
        if paths.is_empty() {
            continue;
        }
        let notice = match (notice, pin) {
            (Notice::Compare, Some(digest)) => {
                let same = super::scripts::identical(
                    fs,
                    store,
                    &Name::new(digest.to_string())?,
                    &root,
                    &paths,
                );
                decide(
                    named,
                    if same {
                        Evidence::Identical
                    } else {
                        Evidence::OtherOrUnknown
                    },
                )
            }
            (cmd, _) => cmd,
        };
        if matches!(notice, Notice::Report) {
            found.push((package.name.clone(), paths));
        }
    }
    Ok(found)
}

/// The commands a package installs: each file or link directly in its
/// `bin/` that is not hidden, executable when it is a file.
pub fn commands<F: FsRead>(fs: &F, package: &F::Dir) -> io::Result<Vec<String>> {
    let bin = match fs.open_dir(package, &Name::new("bin")?) {
        Ok(bin) => bin,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut found = Vec::new();
    for name in fs.read_dir(&bin)? {
        let Some(text) = name.as_os_str().to_str() else {
            continue;
        };
        if text.starts_with('.') {
            continue;
        }
        let metadata = fs.metadata(&bin, &name)?;
        let command = match metadata.kind {
            ObjectKind::File => metadata.permissions.bits() & 0o111 != 0,
            ObjectKind::Symlink => true,
            ObjectKind::Dir | ObjectKind::Other => false,
        };
        if command {
            found.push(text.to_owned());
        }
    }
    Ok(found)
}

/// Whether the prefix has a file or a link at `path`.
pub fn has<F: FsRead>(fs: &F, prefix: &F::Dir, path: &str) -> io::Result<bool> {
    let mut parts: Vec<&str> = path.split('/').collect();
    let Some(last) = parts.pop() else {
        return Ok(false);
    };
    let mut dir: Option<F::Dir> = None;
    for part in parts {
        let parent = dir.as_ref().unwrap_or(prefix);
        match fs.open_dir(parent, &Name::new(part)?) {
            Ok(next) => dir = Some(next),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(false);
            }
            Err(error) => return Err(error),
        }
    }
    match fs.metadata(dir.as_ref().unwrap_or(prefix), &Name::new(last)?) {
        Ok(found) => Ok(matches!(found.kind, ObjectKind::File | ObjectKind::Symlink)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}
