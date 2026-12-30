//! Spec: docs/spec/store.md
//!
//! What the lock holds of a Conda tool: the `packages` list, and nothing
//! more (lock.md). [`locked`] makes it from a solve. The helper's answer is
//! advisory, so every field is checked here, and the URL is composed from
//! the declared channel and never taken from the answer.

use super::channels::package_url;
use super::protocol::SolvedPackage;
use super::virtuals::{NOARCH, PLATFORM};
use crate::store::Sha256;
use std::collections::BTreeMap;

/// One package of a locked Conda tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedPackage {
    pub name: String,
    pub version: String,
    pub build: String,
    /// The upstream URL: channel, `subdir`, file name.
    pub url: String,
    /// The SHA-256 of the archive, which also names its Package object.
    pub sha256: Sha256,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RecordError {
    #[error("the solve has a package with the {field} {value:?}")]
    Field { field: &'static str, value: String },
    #[error("{name}: the {field} {value:?} is not one")]
    Invalid {
        name: String,
        field: &'static str,
        value: String,
    },
    #[error("{name}: channel {channel} of a solve over {channels}")]
    Channel {
        name: String,
        channel: u64,
        channels: usize,
    },
    #[error("the solve has {name} twice")]
    Twice { name: String },
    #[error("the solve has no {name}, the package that was asked for")]
    Absent { name: String },
}

/// Lower-case letters, digits, `_`, `.` and `-`, not starting with `.` or
/// `-`: what a Conda package is called.
fn is_name(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with(['.', '-'])
        && text
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-'))
}

/// Letters, digits, `.`, `_`, `+`, `!` and `-`: a version, a build string or
/// a file name. Nothing that means something in a URL or a path.
fn is_word(text: &str) -> bool {
    !text.is_empty()
        && text.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+' | b'!' | b'-')
        })
}

/// One path segment that names a Conda archive.
fn is_archive_name(text: &str) -> bool {
    is_word(text)
        && !text.starts_with('.')
        && (text.ends_with(".conda") || text.ends_with(".tar.bz2"))
}

fn invalid(package: &SolvedPackage, field: &'static str, value: &str) -> RecordError {
    RecordError::Invalid {
        name: package.name.clone(),
        field,
        value: value.to_owned(),
    }
}

fn one(channels: &[String], package: &SolvedPackage) -> Result<LockedPackage, RecordError> {
    if !is_name(&package.name) {
        return Err(RecordError::Field {
            field: "name",
            value: package.name.clone(),
        });
    }
    if !is_word(&package.version) {
        return Err(invalid(package, "version", &package.version));
    }
    if !is_word(&package.build) {
        return Err(invalid(package, "build", &package.build));
    }
    if package.subdir != PLATFORM && package.subdir != NOARCH {
        return Err(invalid(package, "subdir", &package.subdir));
    }
    if !is_archive_name(&package.file_name) {
        return Err(invalid(package, "file name", &package.file_name));
    }
    let sha256 = Sha256::from_hex(&package.sha256)
        .ok_or_else(|| invalid(package, "sha256", &package.sha256))?;
    let channel = usize::try_from(package.channel)
        .ok()
        .and_then(|index| channels.get(index))
        .ok_or_else(|| RecordError::Channel {
            name: package.name.clone(),
            channel: package.channel,
            channels: channels.len(),
        })?;
    Ok(LockedPackage {
        name: package.name.clone(),
        version: package.version.clone(),
        build: package.build.clone(),
        url: package_url(channel, &package.subdir, &package.file_name),
        sha256,
    })
}

/// The lock's `packages` for a solve, sorted by name. `channels` are the
/// upstream URLs of the tool's channels in the order the solve was asked
/// with (the request carried their mirrored forms; the lock never does), and
/// `asked` is the tool's own package, which a solve must contain.
#[tauten::pure]
pub fn locked(
    channels: &[String],
    solved: &[SolvedPackage],
    asked: &str,
) -> Result<Vec<LockedPackage>, RecordError> {
    let mut packages = BTreeMap::new();
    for package in solved {
        let record = one(channels, package)?;
        if packages.insert(record.name.clone(), record).is_some() {
            return Err(RecordError::Twice {
                name: package.name.clone(),
            });
        }
    }
    if !packages.contains_key(asked) {
        return Err(RecordError::Absent {
            name: asked.to_owned(),
        });
    }
    Ok(packages.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORGE: &str = "https://conda.anaconda.org/conda-forge";

    fn solved(name: &str, subdir: &str, file_name: &str) -> SolvedPackage {
        SolvedPackage {
            name: name.into(),
            version: "1.2".into(),
            build: "h0_0".into(),
            subdir: subdir.into(),
            file_name: file_name.into(),
            sha256: Sha256::of(name.as_bytes()).to_string(),
            size: 10,
            channel: 0,
        }
    }

    fn channels() -> Vec<String> {
        vec![FORGE.to_owned(), "https://repo.corp.example/c".to_owned()]
    }

    #[test]
    fn a_solve_becomes_the_packages_of_the_lock_sorted_by_name() {
        let mut zlib = solved("zlib", "linux-64", "zlib-1.2-h0_0.conda");
        zlib.channel = 1;
        let jq = solved("jq", "linux-64", "jq-1.2-h0_0.tar.bz2");
        let packages = locked(&channels(), &[zlib, jq], "jq").unwrap();
        assert_eq!(
            packages,
            [
                LockedPackage {
                    name: "jq".into(),
                    version: "1.2".into(),
                    build: "h0_0".into(),
                    url: format!("{FORGE}/linux-64/jq-1.2-h0_0.tar.bz2"),
                    sha256: Sha256::of(b"jq"),
                },
                LockedPackage {
                    name: "zlib".into(),
                    version: "1.2".into(),
                    build: "h0_0".into(),
                    url: "https://repo.corp.example/c/linux-64/zlib-1.2-h0_0.conda".into(),
                    sha256: Sha256::of(b"zlib"),
                },
            ]
        );
    }

    #[test]
    fn a_field_that_could_change_the_url_or_the_digest_is_refused() {
        let good = || solved("jq", "noarch", "jq-1.conda");
        type Spoil = fn(&mut SolvedPackage);
        let cases: [(&str, Spoil); 9] = [
            ("name", |p| p.name = "Jq".into()),
            ("name", |p| p.name = "../jq".into()),
            ("version", |p| p.version = "1 2".into()),
            ("build", |p| p.build = String::new()),
            ("subdir", |p| p.subdir = "osx-64".into()),
            ("file name", |p| p.file_name = "../../x.conda".into()),
            ("file name", |p| p.file_name = "jq-1.zip".into()),
            ("file name", |p| p.file_name = "a?b=.conda".into()),
            ("sha256", |p| p.sha256 = "AB".repeat(32)),
        ];
        for (field, spoil) in cases {
            let mut package = good();
            spoil(&mut package);
            let error = locked(&channels(), &[package], "jq").unwrap_err();
            let named = match &error {
                RecordError::Field { field, .. } | RecordError::Invalid { field, .. } => *field,
                other => panic!("{other}"),
            };
            assert_eq!(named, field, "{error}");
        }
    }

    #[test]
    fn a_channel_that_was_not_asked_a_repeat_and_a_missing_root_are_refused() {
        let mut elsewhere = solved("jq", "noarch", "jq-1.conda");
        elsewhere.channel = 2;
        assert!(matches!(
            locked(&channels(), &[elsewhere], "jq"),
            Err(RecordError::Channel { channel: 2, .. })
        ));
        let jq = || solved("jq", "noarch", "jq-1.conda");
        assert_eq!(
            locked(&channels(), &[jq(), jq()], "jq"),
            Err(RecordError::Twice { name: "jq".into() })
        );
        assert_eq!(
            locked(&channels(), &[jq()], "python"),
            Err(RecordError::Absent {
                name: "python".into()
            })
        );
    }
}
