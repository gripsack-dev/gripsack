//! Spec: docs/spec/store.md
//!
//! The state directory as it stands: modes, root files, object names and
//! what a killed process left.

use super::{Checkup, Finding, Left, Opened, Unheld, listed, name, optional};
use crate::deploy;
use crate::deploy::generation::Generation;
use crate::deploy::interpret::Record;
use crate::deploy::origins::{ORIGINS, Origins};
use crate::port::{FsRead, ObjectKind, Permissions};
use crate::state::roots::parse_root;
use crate::store::{Area, Sha256};
use crate::workspace;
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

/// Group and others may write a shared directory; they get nothing of a
/// private one (docs/spec/store.md, "Shared and private").
fn mode(mode: Permissions, shared: bool) -> bool {
    let forbidden = if shared { 0o022 } else { 0o077 };
    mode.bits() & forbidden != 0
}

/// A write that a crash cut short: `NAME.new` or `NAME.newN`.
fn unfinished(text: &str) -> bool {
    text.rsplit_once(".new")
        .is_some_and(|(_, rest)| rest.bytes().all(|byte| byte.is_ascii_digit()))
}

/// The modes of the directories of the state directory (D-0074).
pub(super) fn modes<F: FsRead>(
    fs: &F,
    opened: &Opened<F::Dir>,
    out: &mut Vec<Finding>,
) -> io::Result<()> {
    let mut check = |parent: &F::Dir, text: &str, below: PathBuf, shared: bool| -> io::Result<()> {
        match fs.metadata(parent, &name(text)?) {
            Ok(meta) if meta.kind == ObjectKind::Dir && mode(meta.permissions, shared) => {
                out.push(Finding::Mode {
                    dir: below,
                    mode: meta.permissions,
                    shared,
                });
                Ok(())
            }
            Ok(_) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    };
    // The state directory itself, from its parent.
    if let (Some(parent), Some(leaf)) = (opened.path.parent(), opened.path.file_name())
        && let Some(above) = workspace::reach(fs, parent)?.dirs.pop()
    {
        check(&above, &leaf.to_string_lossy(), PathBuf::new(), true)?;
    }
    let dir = &opened.dir;
    for shared in ["store", "generations"] {
        check(dir, shared, PathBuf::from(shared), true)?;
    }
    for private in [
        "private", "staging", "envs", "roots", "locks", "hooks", "captures",
    ] {
        check(dir, private, PathBuf::from(private), false)?;
    }
    if let Some(roots) = optional(fs, dir, "roots")? {
        for kind in listed(fs, &roots)? {
            check(&roots, &kind, Path::new("roots").join(&kind), false)?;
        }
    }
    let Some(generations) = optional(fs, dir, "generations")? else {
        return Ok(());
    };
    for number in deploy::commit::numbers(fs, &generations)? {
        let text = number.to_string();
        let below = Path::new("generations").join(&text);
        check(&generations, &text, below.clone(), true)?;
        let Some(generation) = optional(fs, &generations, &text)? else {
            continue;
        };
        check(&generation, "session", below.join("session"), false)?;
        // `commands/` only in a generation with a command directory (#610).
        for tree in ["home", "root", "bin", "commands"] {
            check(&generation, tree, below.join(tree), true)?;
            if let Some(served) = optional(fs, &generation, tree)? {
                served_modes(fs, &served, &below.join(tree), &mut check)?;
            }
        }
    }
    Ok(())
}

/// The directories below a generation's `home/`, `root/`, `bin/` or
/// `commands/`: shared.
fn served_modes<F: FsRead>(
    fs: &F,
    dir: &F::Dir,
    below: &Path,
    check: &mut impl FnMut(&F::Dir, &str, PathBuf, bool) -> io::Result<()>,
) -> io::Result<()> {
    for text in listed(fs, dir)? {
        if fs.metadata(dir, &name(&text)?)?.kind != ObjectKind::Dir {
            continue;
        }
        check(dir, &text, below.join(&text), true)?;
        served_modes(
            fs,
            &fs.open_dir(dir, &name(&text)?)?,
            &below.join(&text),
            check,
        )?;
    }
    Ok(())
}

/// The records of `roots/displaced/` and the other root files: what they
/// name that the store lacks, and what cannot be read.
pub(super) fn roots<F: FsRead>(
    fs: &F,
    opened: &Opened<F::Dir>,
    held: &BTreeSet<Sha256>,
    checkup: &mut Checkup,
) -> io::Result<Vec<Record>> {
    let Some(roots) = optional(fs, &opened.dir, "roots")? else {
        return Ok(Vec::new());
    };
    let mut records = Vec::new();
    for kind in listed(fs, &roots)? {
        let below = Path::new("roots").join(&kind);
        let Some(dir) = optional(fs, &roots, &kind)? else {
            continue;
        };
        for file in listed(fs, &dir)? {
            let path = opened.path.join(&below).join(&file);
            if unfinished(&file) {
                checkup.left.push(Left::Unfinished(below.join(&file)));
                continue;
            }
            let bytes = match fs.read(&dir, &name(&file)?) {
                Ok(bytes) => bytes,
                Err(error) => {
                    checkup.findings.push(Finding::Root {
                        path,
                        why: error.to_string(),
                    });
                    continue;
                }
            };
            if kind == "displaced" {
                match serde_json::from_slice::<Record>(&bytes) {
                    Ok(record) => {
                        if !held.contains(&record.object) {
                            checkup.findings.push(Finding::Lost {
                                destination: record.destination.clone(),
                                object: record.object,
                            });
                        }
                        records.push(record);
                    }
                    Err(error) => checkup.findings.push(Finding::Root {
                        path,
                        why: error.to_string(),
                    }),
                }
                continue;
            }
            let parsed = std::str::from_utf8(&bytes).ok().and_then(parse_root);
            match parsed {
                Some(root) => {
                    let objects: Vec<Sha256> = root
                        .objects
                        .into_iter()
                        .filter(|object| !held.contains(object))
                        .collect();
                    if !objects.is_empty() {
                        checkup.unheld.push(Unheld {
                            root: below.join(&file),
                            objects,
                        });
                    }
                }
                None => checkup.findings.push(Finding::Root {
                    path,
                    why: "a line is none of `HEX`, `env HEX`, `workspace PATH` and `environment NAME`"
                        .into(),
                }),
            }
        }
    }
    checkup.records = records.len();
    Ok(records)
}

/// The ledger of origins: what it names that the store lacks, but for what a
/// manifest names too, which is said there; and that it cannot be read.
pub(super) fn origins<F: FsRead>(
    fs: &F,
    opened: &Opened<F::Dir>,
    held: &BTreeSet<Sha256>,
    generations: &[(u64, Generation)],
    findings: &mut Vec<Finding>,
) -> Origins {
    let origins = match Origins::read(fs, &opened.dir) {
        Ok(found) => found.unwrap_or_default(),
        Err(error) => {
            findings.push(Finding::Root {
                path: opened.path.join(ORIGINS),
                why: error.to_string(),
            });
            return Origins::default();
        }
    };
    let said: BTreeSet<Sha256> = generations
        .iter()
        .flat_map(|(_, generation)| &generation.slots)
        .filter_map(|slot| slot.displaced.map(|kept| kept.object))
        .collect();
    findings.extend(
        origins
            .kept()
            .filter(|(_, object)| !held.contains(object) && !said.contains(object))
            .map(|(destination, object)| Finding::Lost {
                destination: destination.to_owned(),
                object,
            }),
    );
    origins
}

/// The objects under `store/` and `private/`, and the `.staged-N` names
/// beside them.
pub(super) fn objects<F: FsRead>(
    fs: &F,
    opened: &Opened<F::Dir>,
    left: &mut Vec<Left>,
) -> io::Result<Vec<(Sha256, Area)>> {
    let mut found = Vec::new();
    for (area, root) in [(Area::Shared, "store"), (Area::Private, "private")] {
        let Some(dir) = optional(fs, &opened.dir, root)? else {
            continue;
        };
        for text in listed(fs, &dir)? {
            match Sha256::from_hex(&text) {
                Some(object) => found.push((object, area)),
                None if text.starts_with(".staged-") => {
                    left.push(Left::Staging(Path::new(root).join(&text)));
                }
                None => {}
            }
        }
    }
    Ok(found)
}

/// What a killed process left in the state directory itself, under
/// `generations/` and under `staging/`.
pub(super) fn leftovers<F: FsRead>(
    fs: &F,
    opened: &Opened<F::Dir>,
    left: &mut Vec<Left>,
) -> io::Result<()> {
    for text in listed(fs, &opened.dir)? {
        if unfinished(&text) {
            left.push(Left::Unfinished(PathBuf::from(text)));
        }
    }
    if let Some(generations) = optional(fs, &opened.dir, "generations")? {
        for text in listed(fs, &generations)? {
            if unfinished(&text) {
                left.push(Left::Unfinished(Path::new("generations").join(text)));
            }
        }
    }
    if let Some(staging) = optional(fs, &opened.dir, "staging")? {
        for text in listed(fs, &staging)? {
            left.push(Left::Staging(Path::new("staging").join(text)));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_short_write_is_its_name_and_new() {
        assert!(unfinished("format.new"));
        assert!(unfinished("roots.new12"));
        assert!(!unfinished("format"));
        assert!(!unfinished("a.newer"));
    }

    #[test]
    fn shared_directories_may_be_entered_and_private_ones_not() {
        assert!(!mode(Permissions::new(0o711), true));
        assert!(!mode(Permissions::new(0o755), true));
        assert!(mode(Permissions::new(0o775), true));
        assert!(!mode(Permissions::new(0o700), false));
        assert!(mode(Permissions::new(0o711), false));
    }
}
