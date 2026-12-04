//! Spec: docs/spec/store.md
//!
//! The frozen Conda closure records and the closure digest, as the 0.63 helper
//! protocol speaks them. Carried from `gripsack-ir` (`workspace_model::lock`,
//! `wheel`, the Conda part of `source` and `identity`) because the protocol, the
//! wheel admission and `tools/conda-helper` need exactly these plain data types;
//! the rest of the IR is gone. They move into `gripsack-manifest::lock` when the
//! 1.0 lock model lands (#474) and the helper speaks the solve-and-download
//! protocol.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// One frozen environment for one conda subdir: the complete transitive
/// closure in canonical order plus the solver policy record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedCondaEnvironment {
    /// Conda subdir, e.g. "linux-64".
    pub platform: String,
    /// Canonical channel URLs in priority order.
    pub channels: Vec<String>,
    /// Solver channel-priority policy record.
    pub channel_priority: ChannelPriority,
    /// Explicit native/Pixi target requirements, distinct from historical solve
    /// facts. Required even when empty so missing policy is not invented.
    pub system_requirements: LockedCondaSystemRequirements,
    /// Virtual packages the solve assumed: measured capabilities with native
    /// declared floors substituted, or facts captured by a Pixi lock. Frozen
    /// runtime admission checks the physical host against explicit requirements
    /// and package MatchSpecs, never treats all historical solve facts as floors.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub virtual_packages: Vec<LockedVirtualPackage>,
    /// Complete transitive closure, canonical order (name, then the
    /// full record identity); enforced by the lock reader.
    pub packages: Vec<LockedCondaPackage>,
    /// Complete binary PyPI closure in canonical normalized-name order.
    /// Absent in retained v2 records; explicit wheel data requires lock v3.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wheels: Vec<LockedWheel>,
    pub materializer: MaterializerPolicy,
}

/// A complete normalized Rattler package record. `sha256` is mandatory:
/// MD5-only records are a strict-import error at solve/import time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedCondaPackage {
    pub name: String,
    pub version: String,
    pub build: String,
    pub build_number: u64,
    pub subdir: String,
    /// Canonical channel URL.
    pub channel: String,
    /// Immutable artifact URL (.conda/.tar.bz2).
    pub url: String,
    /// 64 lowercase hex; enforced by the lock reader.
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indexed_timestamp: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attestations_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub md5: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_bz2_md5: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_bz2_size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "LockedNoArch::is_none")]
    pub noarch: LockedNoArch,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license_family: Option<String>,
    /// Full conda MatchSpec list, preserved verbatim from the record —
    /// host-capability validation evaluates every entry that names a
    /// virtual package against measured host facts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constrains: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_depends: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub python_site_packages_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_exports: Option<LockedRunExports>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purls: Option<BTreeSet<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub track_features: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub features: Option<String>,
}

/// Frozen build-to-runtime dependency metadata, including constraints and
/// noarch exports. Retaining only ordinary `depends` loses these semantics.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedRunExports {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub weak: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub strong: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub noarch: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub weak_constrains: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub strong_constrains: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockedNoArch {
    #[default]
    None,
    Generic,
    Python,
}

impl LockedNoArch {
    pub fn is_none(&self) -> bool {
        matches!(self, LockedNoArch::None)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedVirtualPackage {
    pub name: String,
    pub version: String,
    pub build: String,
}

/// Declared target policy survives even when no selected package needs it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedCondaSystemRequirements {
    /// Canonical name order; each named capability is required, not optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub virtual_packages: Vec<LockedVirtualPackageRequirement>,
    /// Minimum microarchitecture: evaluated by ancestry, not build equality.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archspec: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedVirtualPackageRequirement {
    pub name: String,
    pub minimum_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelPriority {
    Strict,
    Flexible,
}

/// How a frozen closure is materialized. v1 admits exactly one policy
/// each; new policies are a lock-version concern, never silent defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterializerPolicy {
    pub bytecode: BytecodePolicy,
    pub receipt: ReceiptPolicy,
}

/// v1: no .pyc in the prefix; wrappers export PYTHONDONTWRITEBYTECODE=1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BytecodePolicy {
    Suppress,
}

/// v1: origin URL + sha256 recorded per package; incidental timestamps
/// dropped from the normalized conda-meta receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptPolicy {
    NormalizedCondaMeta,
}

const MAX_WHEEL_VERSION_BYTES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WheelSource {
    pub name: String,
    pub version: String,
    pub url: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedWheel {
    pub name: String,
    pub version: String,
    pub filename: String,
    pub url: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_python: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires_dist: Vec<String>,
}

fn metadata(value: &str) -> bool {
    !value.is_empty() && value.trim() == value && !value.chars().any(char::is_control)
}

fn identity(name: &str, version: &str, sha256: &str) -> Result<(), &'static str> {
    if !name.split('-').all(|part| {
        !part.is_empty()
            && part
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    }) {
        return Err("wheel names must use canonical lowercase PEP503 spelling");
    }
    if version.is_empty()
        || version.len() > MAX_WHEEL_VERSION_BYTES
        || !version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".!+-_".contains(&byte))
    {
        return Err("wheel version must be at most 256 path-safe ASCII version characters");
    }
    if !is_sha256_hex(sha256) {
        return Err("wheel sha256 must be exactly 64 lowercase hexadecimal characters");
    }
    Ok(())
}

fn wheel_url(value: &str) -> Result<url::Url, &'static str> {
    if !metadata(value) || !value.starts_with("https://") || value.contains('\\') {
        return Err("wheel URL must be an explicit HTTPS artifact URL without controls");
    }
    let url = url::Url::parse(value).map_err(|_| "invalid wheel URL")?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || value[8..]
            .split('/')
            .next()
            .is_some_and(|authority| authority.contains('@'))
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("wheel URL must be HTTPS without credentials, query or fragment");
    }
    let filename = url.path().rsplit('/').next().unwrap_or("");
    if !filename.ends_with(".whl")
        || filename.len() <= 4
        || !filename
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.+-".contains(&byte))
    {
        return Err("wheel URL must end in an unescaped binary .whl filename");
    }
    Ok(url)
}

impl WheelSource {
    pub fn validate(&self) -> Result<(), &'static str> {
        identity(&self.name, &self.version, &self.sha256)?;
        wheel_url(&self.url)?;
        Ok(())
    }
}

#[allow(dead_code)]
pub(crate) fn validate_sources(wheels: &[WheelSource]) -> Result<(), &'static str> {
    let mut names = std::collections::BTreeSet::new();
    let mut urls = std::collections::BTreeSet::new();
    let mut hashes = std::collections::BTreeSet::new();
    for wheel in wheels {
        wheel.validate()?;
        if !names.insert(&wheel.name) || !urls.insert(&wheel.url) || !hashes.insert(&wheel.sha256) {
            return Err("wheel requests cannot duplicate a name, URL or artifact hash");
        }
    }
    Ok(())
}

impl LockedWheel {
    pub fn validate(&self) -> Result<(), &'static str> {
        identity(&self.name, &self.version, &self.sha256)?;
        let url = wheel_url(&self.url)?;
        if url.path().rsplit('/').next() != Some(self.filename.as_str()) {
            return Err("frozen wheel filename does not match its artifact URL");
        }
        if self.size == Some(0)
            || self
                .requires_python
                .as_deref()
                .is_some_and(|value| !metadata(value))
        {
            return Err("invalid frozen wheel size or Requires-Python metadata");
        }
        if self.requires_dist.iter().any(|value| !metadata(value))
            || self.requires_dist.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err("Requires-Dist metadata must be nonempty, sorted and unique");
        }
        Ok(())
    }
}

fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Optional fields may be absent, but explicit null is not a declaration.
fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// Explicit native Conda solve floors. Nested values inherit the source span.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CondaSystemRequirements {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub libc: Option<CondaLibcRequirement>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub linux: Option<String>,
}

/// Linux libc baseline. Only the `glibc` family is supported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CondaLibcRequirement {
    pub family: String,
    pub version: String,
}

impl CondaSystemRequirements {
    /// Admit decimal, dot-separated Linux versions, not MatchSpecs, wildcards,
    /// vendor suffixes or other libc families.
    pub fn validate(&self) -> Result<(), &'static str> {
        let version = |value: &str| {
            value
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        };
        if let Some(libc) = &self.libc {
            if libc.family != "glibc" {
                return Err("conda system requirements support only the glibc libc family");
            }
            if !version(&libc.version) {
                return Err("conda libc version must be a decimal dot-separated version");
            }
        }
        if self.linux.as_deref().is_some_and(|value| !version(value)) {
            return Err("conda linux version must be a decimal dot-separated version");
        }
        Ok(())
    }

    /// Preserve declared floors in the existing lock/receipt policy shape.
    pub fn locked(&self) -> Result<LockedCondaSystemRequirements, &'static str> {
        self.validate()?;
        let mut virtual_packages = Vec::with_capacity(
            usize::from(self.libc.is_some()) + usize::from(self.linux.is_some()),
        );
        for (name, version) in [
            ("__glibc", self.libc.as_ref().map(|libc| &libc.version)),
            ("__linux", self.linux.as_ref()),
        ] {
            if let Some(version) = version {
                virtual_packages.push(LockedVirtualPackageRequirement {
                    name: name.into(),
                    minimum_version: version.clone(),
                    build: None,
                });
            }
        }
        Ok(LockedCondaSystemRequirements {
            virtual_packages,
            archspec: None,
        })
    }
}

/// Every field is length-delimited and the stream starts with a domain tag.
struct Encoder(Sha256);
impl Encoder {
    fn new(domain: &[u8]) -> Self {
        let mut writer = Self(Sha256::new());
        writer.field(domain);
        writer
    }
    fn field(&mut self, bytes: &[u8]) {
        self.0.update((bytes.len() as u64).to_le_bytes());
        self.0.update(bytes);
    }
    fn text(&mut self, text: &str) {
        self.field(text.as_bytes());
    }
    fn number(&mut self, value: u64) {
        self.field(&value.to_le_bytes());
    }
    fn optional(&mut self, value: &Option<String>) {
        match value {
            Some(value) => {
                self.field(b"some");
                self.text(value);
            }
            None => self.field(b"none"),
        }
    }
    fn finish(self) -> [u8; 32] {
        self.0.finalize().into()
    }
}

/// SHA-256 over the complete normalized records, never over artifact bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClosureDigest([u8; 32]);

impl ClosureDigest {
    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for ClosureDigest {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(output, "{byte:02x}")?;
        }
        Ok(())
    }
}

/// The digest recorded as `resolved.sha256` for a Conda source.
pub fn conda_closure_digest(environment: &LockedCondaEnvironment) -> ClosureDigest {
    let mut writer = Encoder::new(b"gripsack/v6/conda-closure");
    conda(&mut writer, environment);
    ClosureDigest(writer.finish())
}

fn strings(writer: &mut Encoder, values: &[String]) {
    writer.number(values.len() as u64);
    for value in values {
        writer.text(value);
    }
}

/// The complete frozen Conda closure fold: every normalized record
/// field in canonical order. Collections are validity-checked into
/// canonical order by the lock reader, so encoding order is stable.
fn conda(writer: &mut Encoder, environment: &LockedCondaEnvironment) {
    writer.text(&environment.platform);
    writer.number(environment.channels.len() as u64);
    for channel in &environment.channels {
        writer.text(channel);
    }
    writer.field(match environment.channel_priority {
        ChannelPriority::Strict => b"strict",
        ChannelPriority::Flexible => b"flexible",
    });
    writer.number(environment.system_requirements.virtual_packages.len() as u64);
    for requirement in &environment.system_requirements.virtual_packages {
        writer.text(&requirement.name);
        writer.text(&requirement.minimum_version);
        writer.optional(&requirement.build);
    }
    writer.optional(&environment.system_requirements.archspec);
    writer.number(environment.virtual_packages.len() as u64);
    for package in &environment.virtual_packages {
        writer.text(&package.name);
        writer.text(&package.version);
        writer.text(&package.build);
    }
    writer.number(environment.packages.len() as u64);
    for package in &environment.packages {
        writer.text(&package.name);
        writer.text(&package.version);
        writer.text(&package.build);
        writer.number(package.build_number);
        writer.text(&package.subdir);
        writer.text(&package.channel);
        writer.text(&package.url);
        writer.text(&package.sha256);
        optional_number(writer, package.size);
        optional_number(writer, package.timestamp);
        optional_number(writer, package.indexed_timestamp);
        writer.optional(&package.attestations_sha256);
        writer.optional(&package.md5);
        writer.optional(&package.legacy_bz2_md5);
        optional_number(writer, package.legacy_bz2_size);
        writer.optional(&package.arch);
        writer.optional(&package.platform);
        writer.field(match package.noarch {
            LockedNoArch::None => b"noarch-none",
            LockedNoArch::Generic => b"noarch-generic",
            LockedNoArch::Python => b"noarch-python",
        });
        writer.optional(&package.license);
        writer.optional(&package.license_family);
        strings(writer, &package.depends);
        strings(writer, &package.constrains);
        writer.number(package.extra_depends.len() as u64);
        for (extra, dependencies) in &package.extra_depends {
            writer.text(extra);
            strings(writer, dependencies);
        }
        strings(writer, &package.flags);
        writer.optional(&package.python_site_packages_path);
        if let Some(exports) = &package.run_exports {
            writer.field(b"run-exports");
            for requirements in [
                &exports.weak,
                &exports.strong,
                &exports.noarch,
                &exports.weak_constrains,
                &exports.strong_constrains,
            ] {
                strings(writer, requirements);
            }
        } else {
            writer.field(b"no-run-exports");
        }
        if let Some(purls) = &package.purls {
            writer.field(b"package-urls");
            writer.number(purls.len() as u64);
            for purl in purls {
                writer.text(purl);
            }
        } else {
            writer.field(b"no-package-urls");
        }
        strings(writer, &package.track_features);
        writer.optional(&package.features);
    }
    writer.field(match environment.materializer.bytecode {
        BytecodePolicy::Suppress => b"bytecode-suppress",
    });
    writer.field(match environment.materializer.receipt {
        ReceiptPolicy::NormalizedCondaMeta => b"receipt-normalized-conda-meta",
    });
    // Empty historical closures retain exactly their original digest bytes.
    if !environment.wheels.is_empty() {
        writer.field(b"gripsack/v3/conda-wheels");
        writer.number(environment.wheels.len() as u64);
        for wheel in &environment.wheels {
            writer.text(&wheel.name);
            writer.text(&wheel.version);
            writer.text(&wheel.filename);
            writer.text(&wheel.url);
            writer.text(&wheel.sha256);
            optional_number(writer, wheel.size);
            writer.optional(&wheel.requires_python);
            strings(writer, &wheel.requires_dist);
        }
    }
}

fn optional_number(writer: &mut Encoder, value: Option<u64>) {
    match value {
        Some(value) => {
            writer.field(b"some");
            writer.number(value);
        }
        None => writer.field(b"none"),
    }
}
