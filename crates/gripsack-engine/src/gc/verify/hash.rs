//! Spec: docs/spec/store.md
//!
//! `--store`: every object hashed again.

use super::{Checkup, Finding, Opened, name, optional};
use crate::port::FsRead;
use crate::store::object::{RECORD, TREE_RECORD};
use crate::store::{Area, Sha256, tree};
use std::collections::BTreeMap;
use std::io;

/// State of `conda-meta/gripsack-tree` inside a Conda prefix (`#709`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrefixRecord {
    /// Legacy pre-1.7 prefix: no `conda-meta/gripsack-tree` file.
    Absent,
    /// Recorded prefix holding a valid hex tree digest.
    Recorded(Sha256),
    /// `conda-meta/gripsack-tree` exists but is unreadable or not valid hex.
    Malformed,
}

/// Each Package object and the tree the prefix that uses it records, and
/// each Conda prefix with its optional tree record (`#709`).
fn packages<F: FsRead>(
    fs: &F,
    opened: &Opened<F::Dir>,
    objects: &[(Sha256, Area)],
) -> io::Result<(BTreeMap<Sha256, Sha256>, BTreeMap<Sha256, PrefixRecord>)> {
    let mut trees = BTreeMap::new();
    let mut prefixes = BTreeMap::new();
    let Some(store) = optional(fs, &opened.dir, "store")? else {
        return Ok((trees, prefixes));
    };
    let (parents, leaf) = RECORD.rsplit_once('/').unwrap_or(("", RECORD));
    let (_, tree_leaf) = TREE_RECORD.rsplit_once('/').unwrap_or(("", TREE_RECORD));
    for (object, area) in objects {
        if *area != Area::Shared {
            continue;
        }
        let Some(mut dir) = optional(fs, &store, &object.to_string())? else {
            continue;
        };
        let mut reached = true;
        for part in parents.split('/').filter(|part| !part.is_empty()) {
            match optional(fs, &dir, part)? {
                Some(next) => dir = next,
                None => {
                    reached = false;
                    break;
                }
            }
        }
        if !reached {
            continue;
        }
        let bytes = match fs.read(&dir, &name(leaf)?) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let record = match fs.read(&dir, &name(tree_leaf)?) {
            Ok(tree_bytes) => std::str::from_utf8(&tree_bytes)
                .ok()
                .and_then(|text| Sha256::from_hex(text.trim()))
                .map_or(PrefixRecord::Malformed, PrefixRecord::Recorded),
            Err(error) if error.kind() == io::ErrorKind::NotFound => PrefixRecord::Absent,
            Err(_) => PrefixRecord::Malformed,
        };
        prefixes.insert(*object, record);
        for line in String::from_utf8_lossy(&bytes).lines() {
            let mut digests = line.split_whitespace().map(Sha256::from_hex);
            if let (Some(Some(archive)), Some(Some(tree)), None) =
                (digests.next(), digests.next(), digests.next())
            {
                trees.insert(archive, tree);
            }
        }
    }
    Ok((trees, prefixes))
}

/// Hash every object again (`--store`): `E0601` for each that is not what
/// it is named by, and for each recorded Conda prefix whose tree differs from
/// `conda-meta/gripsack-tree` (`#709`).
pub(super) fn hash<F: FsRead>(
    fs: &F,
    opened: &Opened<F::Dir>,
    objects: &[(Sha256, Area)],
    checkup: &mut Checkup,
) -> io::Result<()> {
    let (trees, prefixes) = packages(fs, opened, objects)?;
    for (object, area) in objects {
        if *area == Area::Shared
            && let Some(&record) = prefixes.get(object)
        {
            match record {
                PrefixRecord::Absent => {
                    checkup.prefixes = checkup.prefixes.saturating_add(1);
                }
                PrefixRecord::Recorded(expected) => {
                    let Some(base) = optional(fs, &opened.dir, "store")? else {
                        continue;
                    };
                    let dir = fs.open_dir(&base, &object.name()?)?;
                    let actual = tree::digest_excluding(fs, &dir, TREE_RECORD.as_bytes())?;
                    checkup.hashed = checkup.hashed.saturating_add(1);
                    if actual == expected {
                        checkup.prefixes_verified = checkup.prefixes_verified.saturating_add(1);
                    } else {
                        checkup.findings.push(Finding::CorruptPrefix {
                            object: *object,
                            expected: Some(expected),
                            actual,
                        });
                    }
                }
                PrefixRecord::Malformed => {
                    let Some(base) = optional(fs, &opened.dir, "store")? else {
                        continue;
                    };
                    let dir = fs.open_dir(&base, &object.name()?)?;
                    let actual = tree::digest_excluding(fs, &dir, TREE_RECORD.as_bytes())?;
                    checkup.hashed = checkup.hashed.saturating_add(1);
                    checkup.findings.push(Finding::CorruptPrefix {
                        object: *object,
                        expected: None,
                        actual,
                    });
                }
            }
            continue;
        }
        let root = match area {
            Area::Shared => "store",
            Area::Private => "private",
        };
        let Some(base) = optional(fs, &opened.dir, root)? else {
            continue;
        };
        let dir = fs.open_dir(&base, &object.name()?)?;
        let actual = tree::digest(fs, &dir)?;
        let expected = trees.get(object).copied().unwrap_or(*object);
        checkup.hashed = checkup.hashed.saturating_add(1);
        if actual != expected {
            checkup.findings.push(Finding::Corrupt {
                object: *object,
                area: *area,
                actual,
            });
        }
    }
    Ok(())
}
