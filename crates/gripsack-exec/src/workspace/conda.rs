//! Coherent Conda acquisition, materialization and publication (A3).
//! Explicit update solves through the optional Rattler helper; the core
//! downloads every archive through the bounded FetchContext, verifies
//! SHA-256 and retains archives as flat store objects. Frozen
//! materialization NEVER solves: it re-derives the durable prefix from
//! the frozen lock + policy + canonical store context, stages through
//! the helper, then INDEPENDENTLY validates the tree and receipts from
//! the original archives before admission. Materialization only publishes
//! native fixed-prefix packages; historical image receipts remain data-only.

mod activation;
mod archive;
mod prefix;
mod runtime;
mod toolchain;
pub use toolchain::conda_toolchain_warnings;
mod validate;

pub(super) use activation::activation_environment;
pub(super) use runtime::{admit_host_requirements, admit_native};
pub(crate) use validate::{AdmissionBudget, AdmittedArchives, SystemRuntime};

use super::{artifact::Artifact, inputs};
use crate::{Ctx, ExecError, LifecycleSession, UpdateMode};
use gripsack_conda::CondaHelper;
use gripsack_host::store;
use gripsack_ir::{
    workspace::WorkspacePlatform,
    workspace_model::{
        AcquisitionSource, LockedSource, PixiLockSource, PlatformLibraries, WorkspaceCatalog,
        identity::conda_closure_digest,
        lock::{LockedCondaEnvironment, LockedPin, LockedVirtualPackage, ResolvedPinFields},
    },
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path, PathBuf},
};

/// The runtime receipt persisted with the package publication: exact
/// derivation inputs, the COMPLETE frozen closure (every install-critical
/// record field) and measured ambient needs. Consumer admission
/// re-derives the prefix from `materialization`, binds
/// `final_prefix == producer.root`, and validates host capability against
/// the full depends/constrains MatchSpecs in `closure.packages`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CondaRuntimeReceipt {
    /// Conda subdir, e.g. "linux-64".
    pub platform: String,
    /// 64-hex materialization key (see `materialization_key`).
    pub materialization: String,
    pub final_prefix: PathBuf,
    /// Complete frozen installation authority retained with the native prefix.
    pub closure: LockedCondaEnvironment,
    /// Measured ambient runtime the closure cannot satisfy itself.
    #[serde(default, skip_serializing_if = "SystemRuntime::is_empty")]
    pub system: SystemRuntime,
    /// Declared policy for conda-forge's host platform libraries. The
    /// default is omitted, so receipts published before it stay identical.
    #[serde(default, skip_serializing_if = "PlatformLibraries::is_host_provided")]
    pub platform_libraries: PlatformLibraries,
}

impl CondaRuntimeReceipt {
    /// Whether two receipts bind the same prefix. `system` is excluded: it is
    /// evidence measured from the hash-pinned tree on every realization, so a
    /// newer scanner (more detail, different exclusions) may describe the same
    /// prefix differently without it being a different package (#414).
    ///
    /// Destructured without `..` (#418): a new field does not compile until it
    /// is placed on the binding side or explicitly as evidence.
    pub(crate) fn binds_same_prefix(&self, other: &Self) -> bool {
        let Self {
            platform,
            materialization,
            final_prefix,
            closure,
            system: _evidence,
            platform_libraries,
        } = self;
        *platform == other.platform
            && *materialization == other.materialization
            && *final_prefix == other.final_prefix
            && *closure == other.closure
            && *platform_libraries == other.platform_libraries
    }

    /// `binds_same_prefix` over optional receipts: both absent, or both bind
    /// the same prefix.
    pub(crate) fn bind_same(left: Option<&Self>, right: Option<&Self>) -> bool {
        match (left, right) {
            (Some(left), Some(right)) => left.binds_same_prefix(right),
            (left, right) => left.is_none() && right.is_none(),
        }
    }
}

/// A validated materialization: artifact plus receipt authority.
pub(super) struct CondaMaterialization {
    pub artifact: Artifact,
    pub receipt: CondaRuntimeReceipt,
}

fn failure(output: &str, detail: impl Into<String>) -> ExecError {
    ExecError::Step {
        output: output.into(),
        step: "conda".into(),
        detail: detail.into(),
    }
}

/// Reject an incoherent frozen selection before looking up archives or helpers.
pub(super) fn admit_frozen(
    output: &str,
    source: &AcquisitionSource,
    locked: &LockedCondaEnvironment,
) -> Result<(), ExecError> {
    let result = match source {
        AcquisitionSource::CondaEnvironment(declared) => {
            if declared.wheels.len() != locked.wheels.len()
                || declared.wheels.iter().any(|request| {
                    !locked.wheels.iter().any(|wheel| {
                        wheel.name == request.name
                            && wheel.version == request.version
                            && wheel.url == request.url
                            && wheel.sha256 == request.sha256
                    })
                })
            {
                return Err(failure(
                    output,
                    "frozen wheel set differs from declared hash-pinned requirements",
                ));
            }
            let requirements = gripsack_conda::virtuals::declared_system_requirements(
                declared.system_requirements.as_ref(),
                &locked.platform,
            )
            .map_err(|error| failure(output, error.to_string()))?;
            gripsack_conda::virtuals::validate_frozen_request(
                locked,
                &root_specs(&declared.packages),
                &declared.channels,
                &requirements,
            )
        }
        _ => gripsack_conda::virtuals::validate_frozen_environment(locked, None),
    };
    result.map_err(|error| failure(output, error.to_string()))
}

fn root_specs(packages: &BTreeMap<String, String>) -> Vec<String> {
    packages
        .iter()
        .map(|(name, constraint)| {
            if constraint.trim().is_empty() {
                name.clone()
            } else {
                format!("{name} {constraint}")
            }
        })
        .collect()
}

/// The store namespace for retained original archives — a flat
/// immediate child like every other workspace object, never a nested
/// alternate namespace.
const ARCHIVE_NAMESPACE: &str = "conda-archive";
/// The store namespace for materialized prefixes.
const PREFIX_NAMESPACE: &str = "workspace-conda";
/// Canonical store context version: the flat content-path layout the
/// materialization key is grounded in. A layout change is a new key.
const STORE_CONTEXT: &str = "store-flat-v1";

/// sha256(domain | closure digest | context fields), 64 lowercase hex.
/// The final prefix never enters its own key (no circular hash).
fn materialization_key(locked: &LockedCondaEnvironment, context: &[&str]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"gripsack/v6/conda-materialization");
    hasher.update(conda_closure_digest(locked).to_string().as_bytes());
    for field in context {
        hasher.update((field.len() as u64).to_le_bytes());
        hasher.update(field.as_bytes());
    }
    gripsack_host::process::Sha256Digest::from_bytes(hasher.finalize().into()).to_string()
}

pub(super) fn native_location(
    output: &str,
    home: &Path,
    locked: &LockedCondaEnvironment,
) -> Result<(String, PathBuf), ExecError> {
    let home = home.canonicalize()?;
    let context = home
        .to_str()
        .ok_or_else(|| failure(output, "canonical Conda store context is not UTF-8"))?;
    let key = materialization_key(locked, &["native", STORE_CONTEXT, context]);
    let prefix = store::content_path(&home, PREFIX_NAMESPACE, &key);
    Ok((key, prefix))
}

pub(super) fn retained_archives(
    output: &str,
    home: &Path,
    locked: &LockedCondaEnvironment,
) -> Result<BTreeMap<String, PathBuf>, ExecError> {
    gripsack_conda::virtuals::validate_frozen_environment(locked, None)
        .map_err(|error| failure(output, error.to_string()))?;
    locked
        .packages
        .iter()
        .map(|record| (&record.sha256, record.size))
        .chain(
            locked
                .wheels
                .iter()
                .map(|record| (&record.sha256, record.size)),
        )
        .map(|(digest, size)| {
            let path = verify_archive(output, home, digest, size)?;
            Ok((digest.clone(), path))
        })
        .collect()
}

/// Sharing preflights every original closure before any member can run a helper
/// or publish a prefix. The ordinary materializer still independently validates
/// the resulting tree against these same archive/lock authorities.
pub(super) fn admit_portable_archives(
    output: &str,
    home: &Path,
    locked: &LockedCondaEnvironment,
    archives: &BTreeMap<String, PathBuf>,
    budget: &mut AdmissionBudget,
) -> Result<AdmittedArchives, ExecError> {
    let (_, prefix) = native_location(output, home, locked)?;
    let prefix = prefix
        .to_str()
        .ok_or_else(|| failure(output, "materialization prefix is not UTF-8"))?;
    validate::admit_archives_bounded(output, locked, archives, prefix, budget)
}

fn acquire_locked_archives(
    output: &str,
    ctx: &Ctx,
    locked: &LockedCondaEnvironment,
) -> Result<BTreeMap<String, PathBuf>, ExecError> {
    gripsack_conda::virtuals::validate_frozen_environment(locked, None)
        .map_err(|error| failure(output, error.to_string()))?;
    locked
        .packages
        .iter()
        .map(|record| (&record.name, &record.url, &record.sha256, record.size))
        .chain(
            locked
                .wheels
                .iter()
                .map(|record| (&record.name, &record.url, &record.sha256, record.size)),
        )
        .map(|(name, url, digest, size)| {
            let object = retain_archive(output, ctx, name, url, digest, size)?;
            Ok((digest.clone(), object.join("archive")))
        })
        .collect()
}

fn admitted_materialization(
    locked: &LockedCondaEnvironment,
    key: String,
    prefix: PathBuf,
    archives: &BTreeMap<String, PathBuf>,
    validated: validate::ValidatedTree,
) -> CondaMaterialization {
    let mut retention: std::collections::BTreeSet<PathBuf> = archives
        .values()
        .map(|path| {
            path.parent()
                .expect("retained archive has an object directory")
                .to_path_buf()
        })
        .collect();
    retention.insert(prefix.clone());
    CondaMaterialization {
        artifact: Artifact {
            root: prefix.clone(),
            payload: prefix.clone(),
            tree: validated.tree,
            retention,
        },
        receipt: CondaRuntimeReceipt {
            platform: locked.platform.clone(),
            materialization: key,
            final_prefix: prefix,
            closure: locked.clone(),
            system: validated.system,
            platform_libraries: PlatformLibraries::default(),
        },
    }
}

/// Image derivation is independent of the native home, but binds the complete
/// frozen materialization policy and its declared final destination.
pub(super) fn image_key(locked: &LockedCondaEnvironment, prefix: &str) -> String {
    materialization_key(locked, &["image", prefix])
}

fn retained_prefix_exists(output: &str, prefix: &Path) -> Result<bool, ExecError> {
    match std::fs::symlink_metadata(prefix) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Ok(metadata) if metadata.is_dir() => Ok(true),
        Ok(_) => Err(failure(output, "retained Conda prefix is not a directory")),
        Err(error) => Err(error.into()),
    }
}

/// Read-only admission of an existing native prefix. Absence is deferred
/// production; present but corrupt/incomplete evidence is an error, never repair.
pub(super) fn inspect_retained(
    output: &str,
    home: &Path,
    locked: &LockedCondaEnvironment,
    admitted: Option<&AdmittedArchives>,
) -> Result<Option<CondaMaterialization>, ExecError> {
    let (key, prefix) = match native_location(output, home, locked) {
        Err(ExecError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        result => result?,
    };
    if !retained_prefix_exists(output, &prefix)? {
        return Ok(None);
    }
    let archives = retained_archives(output, home, locked)?;
    let prefix_text = prefix
        .to_str()
        .ok_or_else(|| failure(output, "materialization prefix is not UTF-8"))?;
    let owned;
    let admitted = match admitted {
        Some(admitted) => admitted,
        None => {
            owned = validate::admit_archives(output, locked, &archives)?;
            &owned
        }
    };
    let validated = validate::validate_admitted_tree(
        output,
        locked,
        admitted,
        &prefix,
        prefix_text,
        validate::FileModes::Published,
    )?;
    Ok(Some(admitted_materialization(
        locked, key, prefix, &archives, validated,
    )))
}

pub(super) fn archive_object(home: &Path, sha256: &str) -> PathBuf {
    store::content_path(home, ARCHIVE_NAMESPACE, sha256)
}

fn archive_file(home: &Path, sha256: &str) -> PathBuf {
    archive_object(home, sha256).join("archive")
}

/// Rehash one retained archive against its locked digest. Missing is a
/// missing-input error; a mismatch is corruption, never re-download.
fn verify_archive(
    output: &str,
    home: &Path,
    sha256: &str,
    size: Option<u64>,
) -> Result<PathBuf, ExecError> {
    let path = archive_file(home, sha256);
    let file = std::fs::File::open(&path).map_err(|error| {
        failure(
            output,
            format!(
                "retained conda archive {sha256} is unavailable ({error}); restore it or re-run grip update"
            ),
        )
    })?;
    let actual_size = file.metadata()?.len();
    if size.is_some_and(|size| actual_size != size) {
        return Err(failure(
            output,
            format!("retained archive {sha256} differs from its locked size"),
        ));
    }
    let mut hasher = Sha256::new();
    let mut file = file.take(u64::MAX);
    let mut buffer = [0u8; 65_536];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let actual =
        gripsack_host::process::Sha256Digest::from_bytes(hasher.finalize().into()).to_string();
    if actual != sha256 {
        return Err(failure(
            output,
            format!("retained conda archive {sha256} differs from its locked digest"),
        ));
    }
    Ok(path)
}

/// The optional helper: an explicit `GRIPSACK_CONDA_HELPER` operator override
/// first, else the pinned lazy provisioning service. Absence of both is an
/// explicit error, never a silent fallback to ambient binaries.
fn helper(ctx: &Ctx, output: &str) -> Result<CondaHelper, ExecError> {
    let deadline = std::time::Instant::now()
        .checked_add(gripsack_host::process::Limits::default().timeout)
        .ok_or_else(|| failure(output, "Conda helper deadline overflow"))?;
    let (path, expected) = match std::env::var_os("GRIPSACK_CONDA_HELPER") {
        Some(path) if !path.is_empty() => (PathBuf::from(path), None),
        _ => {
            let provisioned = gripsack_conda::provision::ensure(&ctx.home, &ctx.fetch)
                .map_err(|error| failure(output, error.to_string()))?;
            let pin = gripsack_host::process::Sha256Digest::parse(&provisioned.pin)?;
            (provisioned.path, Some(pin))
        }
    };
    CondaHelper::select(&path, expected, ctx.repository.contents(), deadline)
        .map_err(|error| failure(output, format!("Conda helper selection: {error}")))
}

/// Conda execution supports only Linux x86_64 with glibc.
fn subdir(output: &str, platform: &WorkspacePlatform) -> Result<&'static str, ExecError> {
    use gripsack_ir::workspace::{PlatformAbi, PlatformArch, PlatformOs};
    match (platform.os, platform.arch) {
        (PlatformOs::Linux, PlatformArch::X86_64) => match platform.abi {
            Some(PlatformAbi::Musl) => Err(failure(
                output,
                "conda linux-64 binaries require a glibc target, not musl",
            )),
            None | Some(PlatformAbi::Gnu) => Ok("linux-64"),
            _ => Err(failure(output, "conda linux-64 requires a glibc target")),
        },
        _ => Err(failure(
            output,
            "conda execution supports only Linux x86_64",
        )),
    }
}

/// Measured host facts a solve is grounded in. A foreign target needs its
/// own explicit runtime facts; local measurements are never substituted.
pub(super) fn host_virtual_packages(
    output: &str,
    platform: &WorkspacePlatform,
) -> Result<Vec<LockedVirtualPackage>, ExecError> {
    use gripsack_ir::workspace::{PlatformArch, PlatformOs};
    let host_os = match std::env::consts::OS {
        "linux" => PlatformOs::Linux,
        other => {
            return Err(failure(output, format!("unsupported conda host {other}")));
        }
    };
    let host_arch = match std::env::consts::ARCH {
        "x86_64" => PlatformArch::X86_64,
        other => {
            return Err(failure(
                output,
                format!("unsupported conda host arch {other}"),
            ));
        }
    };
    if platform.os != host_os || platform.arch != host_arch {
        return Err(failure(
            output,
            "cross-platform conda solving requires explicit target runtime facts, not measurements from this host",
        ));
    }
    let fact = |name: &str, version: String, build: &str| LockedVirtualPackage {
        name: name.into(),
        version,
        build: build.into(),
    };
    let mut facts = vec![fact("__unix", "0".into(), "0")];
    let release = crate::facts::platform_release()
        .map_err(|error| failure(output, format!("measuring native OS release: {error}")))?;
    facts.push(fact("__linux", release.version.clone(), "0"));
    if let Some(glibc) = crate::facts::detect()
        .libc
        .as_deref()
        .and_then(|value| value.strip_prefix("glibc-"))
    {
        facts.push(fact("__glibc", glibc.into(), "0"));
    }
    // Solving uses a portable architecture baseline. Native admission measures
    // the physical CPU separately; a solve's assumptions are not capabilities.
    facts.push(fact("__archspec", "1".into(), "x86_64"));
    Ok(facts)
}

/// Retain one archive as a verified flat store object. Existing objects
/// are re-verified, never re-downloaded; new objects are downloaded
/// through the bounded FetchContext (sha256-verified) and published
/// through the common publication authority.
fn retain_archive(
    output: &str,
    ctx: &Ctx,
    name: &str,
    url: &str,
    sha256: &str,
    size: Option<u64>,
) -> Result<PathBuf, ExecError> {
    let object = archive_object(&ctx.home, sha256);
    match std::fs::symlink_metadata(&object) {
        Ok(metadata) if metadata.is_dir() => {
            return verify_archive(output, &ctx.home, sha256, size).map(|_| object);
        }
        Ok(_) => return Err(failure(output, "retained Conda archive is not a directory")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let download = ctx
        .fetch
        .download_verified(url, sha256)
        .map_err(|error| failure(output, format!("{name} archive download: {error}")))?;
    let actual_size = download.file.as_file().metadata()?.len();
    if size.is_some_and(|size| actual_size != size) {
        return Err(failure(
            output,
            format!("archive {name} differs from its locked size"),
        ));
    }
    let stage = tempfile::Builder::new()
        .prefix("grip-conda-archive-")
        .tempdir()?;
    let payload = stage.path().join("archive");
    download
        .file
        .persist(&payload)
        .map_err(|error| failure(output, format!("archive spool: {}", error.error)))?;
    crate::source::publish(ctx, ARCHIVE_NAMESPACE, stage.path(), &object)?;
    Ok(object)
}

/// Materialize a frozen closure into its native store prefix.
/// Never solves. New prefixes acquire missing archives by locked URL/digest;
/// retained prefixes require their existing evidence. The staged tree is
/// independently validated from original archives before admission.
pub(super) fn materialize_locked(
    ctx: &Ctx,
    session: &LifecycleSession,
    output: &str,
    locked: &LockedCondaEnvironment,
) -> Result<CondaMaterialization, ExecError> {
    materialize_with_inputs(ctx, session, output, locked, MaterializationInputs::Acquire)
}

/// Offline sharing never consults URLs, helper overrides or provisioning.
/// The caller has retained the complete verified archive set and selected the
/// core-pinned helper before entering the common materialization service.
pub(super) fn materialize_offline(
    ctx: &Ctx,
    session: &LifecycleSession,
    output: &str,
    locked: &LockedCondaEnvironment,
    helper: &CondaHelper,
    admitted: &AdmittedArchives,
) -> Result<CondaMaterialization, ExecError> {
    materialize_with_inputs(
        ctx,
        session,
        output,
        locked,
        MaterializationInputs::Offline(helper, admitted),
    )
}

enum MaterializationInputs<'a> {
    Acquire,
    Offline(&'a CondaHelper, &'a AdmittedArchives),
}

fn materialize_with_inputs(
    ctx: &Ctx,
    session: &LifecycleSession,
    output: &str,
    locked: &LockedCondaEnvironment,
    inputs: MaterializationInputs<'_>,
) -> Result<CondaMaterialization, ExecError> {
    if session.home() != ctx.home {
        return Err(failure(
            output,
            "conda materialization belongs to another home",
        ));
    }
    let (key, final_prefix) = native_location(output, &ctx.home, locked)?;
    let prefix_text = final_prefix
        .to_str()
        .ok_or_else(|| failure(output, "materialization prefix is not UTF-8"))?
        .to_owned();
    // 1. Retained prefixes must keep their original evidence; cold prefixes
    //    reconstruct only the frozen archive bytes, without solving or repodata.
    let reuse = retained_prefix_exists(output, &final_prefix)?;
    let archives = if reuse || matches!(inputs, MaterializationInputs::Offline(..)) {
        retained_archives(output, &ctx.home, locked)?
    } else {
        acquire_locked_archives(output, ctx, locked)?
    };
    let owned_admission;
    let admitted_archives = match &inputs {
        MaterializationInputs::Offline(_, admitted) => *admitted,
        MaterializationInputs::Acquire => {
            owned_admission = validate::admit_archives(output, locked, &archives)?;
            &owned_admission
        }
    };
    // 2. Idempotent native reuse validates the prefix from original archives.
    if reuse {
        let validated = validate::validate_admitted_tree(
            output,
            locked,
            admitted_archives,
            &final_prefix,
            &prefix_text,
            validate::FileModes::Published,
        )?;
        return Ok(admitted_materialization(
            locked,
            key,
            final_prefix,
            &archives,
            validated,
        ));
    }
    let owned_staging = tempfile::Builder::new()
        .prefix("grip-conda-materialize-")
        .tempdir()?;
    let staging = owned_staging.path();
    let mut attempt = [0u8; 8];
    getrandom::fill(&mut attempt).map_err(std::io::Error::other)?;
    let archive_args: Vec<(String, PathBuf)> = archives
        .iter()
        .map(|(sha256, path)| (sha256.clone(), path.clone()))
        .collect();
    let acquired_helper;
    let helper = match inputs {
        MaterializationInputs::Acquire => {
            acquired_helper = helper(ctx, output)?;
            &acquired_helper
        }
        MaterializationInputs::Offline(helper, _) => helper,
    };
    helper
        .materialize(
            u64::from_le_bytes(attempt),
            locked,
            &final_prefix,
            staging,
            &archive_args,
        )
        .map_err(|error| failure(output, format!("conda materialize: {error}")))?;
    let validated = validate::validate_admitted_tree(
        output,
        locked,
        admitted_archives,
        staging,
        &prefix_text,
        validate::FileModes::Staged,
    )?;
    // 4. Publish only after independent admission of the complete native tree.
    crate::source::publish(ctx, PREFIX_NAMESPACE, staging, &final_prefix)?;
    Ok(admitted_materialization(
        locked,
        key,
        final_prefix,
        &archives,
        validated,
    ))
}

/// Complete archive admission before returning a pin. The caller holds GC
/// exclusion until the repository lock and its consumer root agree.
fn admit_update_archives(
    name: &str,
    ctx: &Ctx,
    environment: &LockedCondaEnvironment,
    mode: UpdateMode,
    wheel_spools: &BTreeMap<String, tempfile::NamedTempFile>,
) -> Result<(), ExecError> {
    let mut archives = BTreeMap::new();
    // Check mode must keep its private originals alive until cross-format
    // ownership, dependency and aggregate expansion admission has completed.
    let mut downloads = Vec::new();
    for record in &environment.packages {
        if mode == UpdateMode::Publish {
            let object = retain_archive(
                name,
                ctx,
                &record.name,
                &record.url,
                &record.sha256,
                record.size,
            )?;
            archives.insert(record.sha256.clone(), object.join("archive"));
        } else {
            let download = ctx
                .fetch
                .download_verified(&record.url, &record.sha256)
                .map_err(|error| {
                    failure(name, format!("{} archive download: {error}", record.name))
                })?;
            archives.insert(record.sha256.clone(), download.file.path().to_path_buf());
            downloads.push(download.file);
        }
    }
    for wheel in &environment.wheels {
        if mode == UpdateMode::Publish {
            let object = retain_archive(
                name,
                ctx,
                &wheel.name,
                &wheel.url,
                &wheel.sha256,
                wheel.size,
            )?;
            archives.insert(wheel.sha256.clone(), object.join("archive"));
        } else if let Some(spool) = wheel_spools.get(&wheel.sha256) {
            archives.insert(wheel.sha256.clone(), spool.path().to_path_buf());
        } else {
            let download = ctx
                .fetch
                .download_verified(&wheel.url, &wheel.sha256)
                .map_err(|error| {
                    failure(name, format!("{} wheel download: {error}", wheel.name))
                })?;
            archives.insert(wheel.sha256.clone(), download.file.path().to_path_buf());
            downloads.push(download.file);
        }
    }
    validate::admit_archives(name, environment, &archives)?;
    Ok(())
}

/// Explicit update solves/imports and admits a candidate. Nothing here can
/// replace the consumer root of a built output or of the published lock.
pub(crate) fn resolve_update(
    ctx: &Ctx,
    session: &LifecycleSession,
    name: &str,
    source: &AcquisitionSource,
    platform: &WorkspacePlatform,
    workspace: &WorkspaceCatalog,
    mode: UpdateMode,
) -> Result<(LockedPin, BTreeSet<PathBuf>), ExecError> {
    let subdir = subdir(name, platform)?;
    let mut attempt = [0u8; 8];
    getrandom::fill(&mut attempt).map_err(std::io::Error::other)?;
    let attempt = u64::from_le_bytes(attempt);
    let mut locked_source = source.locked();
    let mut wheel_spools = BTreeMap::new();
    let mut retention = BTreeSet::new();
    let environment = match source {
        AcquisitionSource::CondaEnvironment(declared) => {
            if !declared.platforms.is_empty() && !declared.platforms.contains(platform) {
                return Err(failure(
                    name,
                    "requesting platform is not in the declared conda platforms",
                ));
            }
            let requirements = gripsack_conda::virtuals::declared_system_requirements(
                declared.system_requirements.as_ref(),
                subdir,
            )
            .map_err(|error| failure(name, error.to_string()))?;
            let mut facts = host_virtual_packages(name, platform)?;
            gripsack_conda::virtuals::apply_solve_baseline(&requirements, &mut facts)
                .map_err(|error| failure(name, error.to_string()))?;
            let helper = helper(ctx, name)?;
            let mut environment = helper
                .resolve(
                    attempt,
                    &declared.channels,
                    &declared.packages,
                    subdir,
                    &facts,
                    &requirements,
                )
                .map_err(|error| failure(name, format!("conda solve: {error}")))?;
            gripsack_conda::virtuals::validate_solved_environment(
                &environment,
                &root_specs(&declared.packages),
                &declared.channels,
                &facts,
                &requirements,
            )
            .map_err(|error| failure(name, error.to_string()))?;
            for request in &declared.wheels {
                let wheel = if mode == UpdateMode::Publish {
                    let object = retain_archive(
                        name,
                        ctx,
                        &request.name,
                        &request.url,
                        &request.sha256,
                        None,
                    )?;
                    gripsack_conda::wheels::inspect(&object.join("archive"), request).map_err(
                        |error| failure(name, format!("wheel {} metadata: {error}", request.name)),
                    )?
                } else {
                    let download = ctx.fetch.download_verified(&request.url, &request.sha256)?;
                    let wheel = gripsack_conda::wheels::inspect(download.file.path(), request)
                        .map_err(|error| {
                            failure(name, format!("wheel {} metadata: {error}", request.name))
                        })?;
                    wheel_spools.insert(request.sha256.clone(), download.file);
                    wheel
                };
                environment.wheels.push(wheel);
            }
            environment
                .wheels
                .sort_by(|left, right| left.name.cmp(&right.name));
            environment
        }
        AcquisitionSource::PixiLock(declared) => {
            let mut read_input = |input_name: &str| -> Result<(Vec<u8>, String), ExecError> {
                let declaration = workspace
                    .inputs
                    .iter()
                    .find(|input| input.name == *input_name)
                    .ok_or_else(|| {
                        failure(
                            name,
                            format!("pixi import names unknown input {input_name:?}"),
                        )
                    })?;
                let captured;
                let _stage;
                match mode {
                    UpdateMode::Check => {
                        (_stage, captured) = inputs::capture_readonly(
                            &ctx.repository,
                            &ctx.home,
                            declaration,
                            ctx.fetch.limits(),
                        )?;
                    }
                    UpdateMode::Publish => {
                        captured = inputs::capture(ctx, session, declaration)?;
                        retention.insert(captured.artifact.root.clone());
                    }
                }
                let bytes = std::fs::read(captured.binding_path())?;
                Ok((bytes, captured.identity.to_string()))
            };
            let (manifest, manifest_sha256) = read_input(&declared.manifest)?;
            let (lock, lock_sha256) = read_input(&declared.lock)?;
            let manifest = String::from_utf8(manifest)
                .map_err(|_| failure(name, "pixi manifest is not UTF-8"))?;
            let lock =
                String::from_utf8(lock).map_err(|_| failure(name, "pixi lock is not UTF-8"))?;
            let helper = helper(ctx, name)?;
            let environment = helper
                .import_pixi(attempt, &manifest, &lock, &declared.environment, subdir)
                .map_err(|error| failure(name, format!("pixi import: {error}")))?;
            if let LockedSource::PixiLock(locked) = &mut locked_source {
                locked.manifest_sha256 = Some(manifest_sha256);
                locked.lock_sha256 = Some(lock_sha256);
            }
            environment
        }
        AcquisitionSource::Fetch(_) | AcquisitionSource::Package { .. } => {
            return Err(failure(
                name,
                "non-Conda sources do not resolve through the Conda helper",
            ));
        }
    };
    if environment.platform != subdir {
        return Err(failure(
            name,
            format!(
                "helper returned subdir {:?} for requested {subdir:?}",
                environment.platform
            ),
        ));
    }
    admit_frozen(name, source, &environment)?;
    // Retain and admit every exact archive before the pin can name it. Check
    // mode enforces the same policy without publishing store objects or roots.
    admit_update_archives(name, ctx, &environment, mode, &wheel_spools)?;
    let digest = conda_closure_digest(&environment).to_string();
    Ok((
        LockedPin {
            output: name.into(),
            source: locked_source,
            resolved: ResolvedPinFields {
                sha256: Some(digest),
                ..Default::default()
            },
            conda: Some(environment),
        },
        retention,
    ))
}

/// Frozen pixi freshness: re-capture the declared inputs and compare
/// their content identities against the lock-recorded digests. A
/// changed manifest or lock document can never silently reuse a closure
/// solved against different bytes.
pub(crate) fn verify_pixi_inputs(
    ctx: &Ctx,
    session: &LifecycleSession,
    workspace: &WorkspaceCatalog,
    output: &str,
    declared: &PixiLockSource,
    pin: &LockedPin,
) -> Result<(), ExecError> {
    let LockedSource::PixiLock(locked) = &pin.source else {
        return Err(failure(output, "pixi pin lost its locked source"));
    };
    for (input_name, recorded) in [
        (&declared.manifest, &locked.manifest_sha256),
        (&declared.lock, &locked.lock_sha256),
    ] {
        let declaration = workspace
            .inputs
            .iter()
            .find(|input| input.name == *input_name)
            .ok_or_else(|| {
                failure(
                    output,
                    format!("pixi import names unknown input {input_name:?}"),
                )
            })?;
        let captured = inputs::capture(ctx, session, declaration)?;
        let expected = recorded.as_deref().ok_or_else(|| {
            failure(
                output,
                format!("pixi input {input_name:?} has no lock-recorded identity; run grip update"),
            )
        })?;
        if captured.identity.to_string() != expected {
            return Err(failure(
                output,
                format!("pixi input {input_name:?} changed after its lock; run grip update"),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod baseline_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn frozen_acquisition_binds_declared_baseline_before_archive_access() {
        let declaration = json!({
            "kind":"conda_environment", "channels":["conda-forge"], "packages":{"python":"*"},
            "system_requirements":{"libc":{"family":"glibc","version":"2.28"},"linux":"4.18"},
            "span":{"file":"workspace.ts","line":1}
        });
        let source: AcquisitionSource = serde_json::from_value(declaration.clone()).unwrap();
        let AcquisitionSource::CondaEnvironment(declared) = &source else {
            unreachable!()
        };
        let requirements = declared
            .system_requirements
            .as_ref()
            .unwrap()
            .locked()
            .unwrap();
        let mut locked: LockedCondaEnvironment = serde_json::from_value(json!({
            "platform":"linux-64", "channels":["https://conda.anaconda.org/conda-forge"],
            "channel_priority":"strict", "system_requirements":requirements,
            "virtual_packages":[
                {"name":"__glibc","version":"2.28","build":"0"},
                {"name":"__linux","version":"4.18","build":"0"}
            ],
            "packages":[{
                "name":"python","version":"3.12.7","build":"fixture_0","build_number":0,
                "subdir":"linux-64","channel":"https://conda.anaconda.org/conda-forge",
                "url":"https://conda.anaconda.org/conda-forge/linux-64/python-3.12.7-fixture_0.conda",
                "sha256":"0".repeat(64),"depends":["__glibc >=2.17"],"constrains":[]
            }],
            "materializer":{"bytecode":"suppress","receipt":"normalized_conda_meta"}
        })).unwrap();
        assert!(admit_frozen("python", &source, &locked).is_ok());
        for replacement in [
            json!({}),
            json!({"libc":{"family":"glibc","version":"2.29"},"linux":"4.18"}),
            json!({"libc":{"family":"glibc","version":"2.28"},"linux":"5.14"}),
        ] {
            let mut changed = declaration.clone();
            changed["system_requirements"] = replacement;
            let changed: AcquisitionSource = serde_json::from_value(changed).unwrap();
            assert!(admit_frozen("python", &changed, &locked).is_err());
        }
        let mut removed = declaration;
        removed
            .as_object_mut()
            .unwrap()
            .remove("system_requirements");
        let removed: AcquisitionSource = serde_json::from_value(removed).unwrap();
        assert!(admit_frozen("python", &removed, &locked).is_err());
        // A retained v6 lock without declared floors remains executable; its
        // updater fact is not promoted to a runtime glibc minimum.
        locked.system_requirements = Default::default();
        locked.virtual_packages[0].version = "2.39".into();
        assert!(admit_frozen("python", &removed, &locked).is_ok());
    }

    #[test]
    fn frozen_wheels_cannot_be_added_removed_or_rebound_without_authoring_change() {
        let request = json!({
            "name":"fixture-wheel","version":"1.0",
            "url":"https://example.invalid/fixture_wheel-1.0-py3-none-any.whl",
            "sha256":"a".repeat(64)
        });
        let declaration = json!({
            "kind":"conda_environment","channels":["conda-forge"],"packages":{"python":"3.12.*"},
            "wheels":[request],"span":{"file":"workspace.ts","line":1}
        });
        let source: AcquisitionSource = serde_json::from_value(declaration.clone()).unwrap();
        let mut locked: LockedCondaEnvironment = serde_json::from_value(json!({
            "platform":"linux-64","channels":["https://conda.anaconda.org/conda-forge"],
            "channel_priority":"strict","system_requirements":{},
            "packages":[{
                "name":"python","version":"3.12.7","build":"fixture_0","build_number":0,
                "subdir":"linux-64","channel":"https://conda.anaconda.org/conda-forge",
                "url":"https://conda.anaconda.org/conda-forge/linux-64/python-3.12.7-fixture_0.conda",
                "sha256":"0".repeat(64)
            }],
            "wheels":[{
                "name":"fixture-wheel","version":"1.0","filename":"fixture_wheel-1.0-py3-none-any.whl",
                "url":"https://example.invalid/fixture_wheel-1.0-py3-none-any.whl",
                "sha256":"a".repeat(64),"requires_dist":[]
            }],
            "materializer":{"bytecode":"suppress","receipt":"normalized_conda_meta"}
        })).unwrap();
        assert!(admit_frozen("python", &source, &locked).is_ok());
        for (field, value) in [
            ("name", "other"),
            ("version", "2.0"),
            ("url", "https://example.invalid/other.whl"),
            ("sha256", &"b".repeat(64)),
        ] {
            let mut changed = declaration.clone();
            changed["wheels"][0][field] = json!(value);
            let changed = serde_json::from_value(changed).unwrap();
            assert!(admit_frozen("python", &changed, &locked).is_err());
        }
        let mut removed = declaration;
        removed.as_object_mut().unwrap().remove("wheels");
        let removed = serde_json::from_value(removed).unwrap();
        assert!(admit_frozen("python", &removed, &locked).is_err());
        locked.wheels.clear();
        assert!(admit_frozen("python", &source, &locked).is_err());
    }
}

#[cfg(test)]
mod receipt_upgrade_tests {
    use super::CondaRuntimeReceipt;

    // Real `cli-conda` receipts for the same prefix, written by core 0.58 and
    // 0.59 (home path sanitized). 0.59 added `system.required_by`; the prefix
    // is the same package, so reuse must not depend on that evidence (#414).
    const RELEASED_0_58: &str = include_str!("conda/fixtures/receipt-0.58.json");
    const RELEASED_0_59: &str = include_str!("conda/fixtures/receipt-0.59.json");

    fn parse(json: &str) -> CondaRuntimeReceipt {
        serde_json::from_str(json).expect("released receipt bytes still deserialize")
    }

    #[test]
    fn receipt_written_by_previous_release_binds_the_same_prefix() {
        let old = parse(RELEASED_0_58);
        let new = parse(RELEASED_0_59);
        assert_ne!(
            old, new,
            "fixture must exercise differing measured evidence"
        );
        assert!(old.binds_same_prefix(&new));
        assert!(new.binds_same_prefix(&old));
    }

    #[test]
    fn binding_fields_still_distinguish_prefixes() {
        let old = parse(RELEASED_0_58);
        let mut other = old.clone();
        other.materialization = "0".repeat(64);
        assert!(!old.binds_same_prefix(&other));
        let mut other = old.clone();
        other.final_prefix.push("elsewhere");
        assert!(!old.binds_same_prefix(&other));
        let mut other = old.clone();
        other
            .closure
            .channels
            .push("https://example.invalid/channel".into());
        assert!(!old.binds_same_prefix(&other));
    }
}
