//! Spec: docs/spec/store.md
//!
//! One package laid into the staged prefix: its tree walked beside the
//! prefix's, each file linked, copied or rewritten.

use super::{DIRECTORY, EXECUTABLE, FILE, Layout, Part, PrefixCaps, PrefixError};
use crate::fetch::conda::relocate::{self, Placeholder};
use crate::port::{Fs, Metadata, Name, ObjectKind};
use crate::store::object;
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

/// Ensure `name` is a directory under `parent`, creating it or replacing a
/// non-directory left by an earlier package (`#860`).
fn ensure_child_dir<F: Fs>(fs: &F, parent: &F::Dir, name: &Name) -> io::Result<F::Dir> {
    match fs.open_dir(parent, name) {
        Ok(dir) => Ok(dir),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs.create_dir(parent, name, DIRECTORY)?;
            fs.open_dir(parent, name)
        }
        Err(_) => {
            match fs.metadata(parent, name) {
                Ok(found) if found.kind == ObjectKind::Dir => {}
                Ok(_) => {
                    fs.unlink(parent, name)?;
                    fs.create_dir(parent, name, DIRECTORY)?;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    fs.create_dir(parent, name, DIRECTORY)?;
                }
                Err(error) => return Err(error),
            }
            fs.open_dir(parent, name)
        }
    }
}

/// The directory `parts` below `root`, made when missing. Something else in
/// the way, which an earlier package left, is replaced.
pub(super) fn made<F: Fs>(fs: &F, root: &F::Dir, parts: &[&str]) -> io::Result<Option<F::Dir>> {
    let mut dir: Option<F::Dir> = None;
    for part in parts {
        let name = Name::new(*part)?;
        let parent = dir.as_ref().unwrap_or(root);
        let next = ensure_child_dir(fs, parent, &name)?;
        dir = Some(next);
    }
    Ok(dir)
}

/// Make room for `name` in `dir`: a later package's file replaces an
/// earlier one's, as a Conda install does.
fn vacate<F: Fs>(fs: &F, dir: &F::Dir, name: &Name) -> io::Result<()> {
    match fs.metadata(dir, name) {
        Ok(found) if found.kind == ObjectKind::Dir => fs.remove_tree(dir, name),
        Ok(_) => fs.unlink(dir, name),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub(super) fn write_new<F: Fs>(
    fs: &F,
    dir: &F::Dir,
    name: &Name,
    bytes: &[u8],
    executable: bool,
) -> io::Result<()> {
    let mut file = match fs.create_file(dir, name, FILE) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            vacate(fs, dir, name)?;
            fs.create_file(dir, name, FILE)?
        }
        Err(error) => return Err(error),
    };
    fs.write(&mut file, bytes)?;
    // Non-executable files were already created with `FILE` (0600, zero
    // execute bits under any umask), and `seal_prefix` sets every file's
    // final `0444`/`0555` mode before syncing.
    if executable {
        fs.set_mode(&file, EXECUTABLE)?;
    }
    Ok(())
}

/// What laying the packages learns, for the checks and the seal.
#[derive(Default)]
pub(super) struct StageFacts<'a> {
    pub(super) links: BTreeMap<String, &'a str>,
    pub(super) aliases: object::Aliases,
}

/// One package being laid into the staged prefix.
struct Laying<'p, 'a, F: Fs> {
    fs: &'p F,
    staged_root: &'p F::Dir,
    layout: &'p Layout,
    /// The prefix's final path, which rewritten files hold.
    prefix: &'p [u8],
    part: &'p Part<'a>,
}

impl<'a, F: Fs> Laying<'_, 'a, F> {
    /// Walk `(from_dir, to_dir)` side-by-side holding open directory handles,
    /// calling `vacate` only on `AlreadyExists` (`#860`).
    fn lay_dir(
        &self,
        from_dir: &F::Dir,
        to_dir: &F::Dir,
        from_prefix: &str,
        to_prefix: &str,
        facts: &mut StageFacts<'a>,
    ) -> Result<(), PrefixError> {
        let archive = self.part.archive;
        for name in self.fs.read_dir(from_dir)? {
            let text = name.as_os_str().to_str().ok_or_else(|| PrefixError::Path {
                archive,
                path: format!("{from_prefix}{}", name.as_path().display()),
            })?;
            let from_path = format!("{from_prefix}{text}");
            if from_path == "info" {
                continue;
            }
            let meta = self.fs.metadata(from_dir, &name)?;
            match meta.kind {
                ObjectKind::Dir => {
                    let child_from = self.fs.open_dir(from_dir, &name)?;
                    let (child_to, next_to_prefix) =
                        self.child_to(to_dir, &name, text, from_prefix, to_prefix)?;
                    if !facts.aliases.is_empty() {
                        let dir_key = next_to_prefix.trim_end_matches('/');
                        facts.aliases.remove(Path::new(dir_key));
                    }
                    self.lay_dir(
                        &child_from,
                        &child_to,
                        &format!("{from_path}/"),
                        &next_to_prefix,
                        facts,
                    )?;
                }
                ObjectKind::Symlink => {
                    self.lay_symlink(from_dir, to_dir, &name, format!("{to_prefix}{text}"), facts)?;
                }
                ObjectKind::File => {
                    let target = format!("{to_prefix}{text}");
                    if !facts.aliases.is_empty() {
                        facts.aliases.remove(Path::new(&target));
                    }
                    let rule: Option<&Placeholder> = self.layout.rewrites.get(&from_path);
                    match rule {
                        Some(rule) => self.rewrite_file(from_dir, to_dir, &name, rule)?,
                        None => self.link_file(from_dir, to_dir, &name, &meta, target, facts)?,
                    }
                }
                ObjectKind::Other => {}
            }
        }
        Ok(())
    }

    /// The directory of the prefix that a directory of the package goes to,
    /// and its path in the prefix.
    fn child_to(
        &self,
        to_dir: &F::Dir,
        name: &Name,
        text: &str,
        from_prefix: &str,
        to_prefix: &str,
    ) -> Result<(F::Dir, String), PrefixError> {
        // Handle `noarch: python` top-level directory remapping once
        // at depth 0, then walk every nested level directly by FD.
        if from_prefix.is_empty()
            && let Some(lib) = &self.layout.python
        {
            if text == "site-packages" {
                let dest = format!("{lib}/site-packages");
                let parts: Vec<&str> = dest.split('/').collect();
                let dir = made(self.fs, self.staged_root, &parts)?.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "empty noarch target")
                })?;
                return Ok((dir, format!("{dest}/")));
            }
            if text == "python-scripts" {
                let dir = ensure_child_dir(self.fs, self.staged_root, &Name::new("bin")?)?;
                return Ok((dir, String::from("bin/")));
            }
        }
        let dir = ensure_child_dir(self.fs, to_dir, name)?;
        Ok((dir, format!("{to_prefix}{text}/")))
    }

    fn lay_symlink(
        &self,
        from_dir: &F::Dir,
        to_dir: &F::Dir,
        name: &Name,
        target: String,
        facts: &mut StageFacts<'a>,
    ) -> Result<(), PrefixError> {
        if !facts.aliases.is_empty() {
            facts.aliases.remove(Path::new(&target));
        }
        let link_target = self.fs.read_link(from_dir, name)?;
        match self.fs.symlink(to_dir, name, &link_target) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                vacate(self.fs, to_dir, name)?;
                self.fs.symlink(to_dir, name, &link_target)?;
            }
            Err(error) => return Err(error.into()),
        }
        facts.links.insert(target, self.part.name);
        Ok(())
    }

    /// A file the package lists with a placeholder: a copy rewritten for
    /// the prefix.
    fn rewrite_file(
        &self,
        from_dir: &F::Dir,
        to_dir: &F::Dir,
        name: &Name,
        rule: &Placeholder,
    ) -> Result<(), PrefixError> {
        let archive = self.part.archive;
        let (file, file_meta) = self.fs.open_file_with_metadata(from_dir, name)?;
        let bytes = self.fs.read_file(&file)?;
        let rewritten = relocate::rewrite(&bytes, rule, self.prefix)
            .map_err(|source| PrefixError::Relocate { archive, source })?;
        let executable = file_meta.permissions.bits() & 0o111 != 0;
        write_new(self.fs, to_dir, name, &rewritten, executable)?;
        Ok(())
    }

    /// Any other file: a second name of the package's, else a copy.
    fn link_file(
        &self,
        from_dir: &F::Dir,
        to_dir: &F::Dir,
        name: &Name,
        meta: &Metadata,
        target: String,
        facts: &mut StageFacts<'a>,
    ) -> Result<(), PrefixError> {
        let witness = if self
            .fs
            .prefix_link_admitted(self.staged_root, from_dir, to_dir)
        {
            Some((
                meta.object,
                meta.permissions,
                matches!(meta.permissions.bits(), 0o444 | 0o555),
            ))
        } else {
            None
        };
        let linked = if matches!(witness, Some((_, _, false))) {
            false
        } else {
            match self.fs.hard_link(from_dir, name, to_dir, name) {
                Ok(()) => true,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    vacate(self.fs, to_dir, name)?;
                    self.fs.hard_link(from_dir, name, to_dir, name).is_ok()
                }
                Err(_) => false,
            }
        };
        if !linked {
            let (file, file_meta) = self.fs.open_file_with_metadata(from_dir, name)?;
            let executable = file_meta.permissions.bits() & 0o111 != 0;
            write_new(
                self.fs,
                to_dir,
                name,
                &self.fs.read_file(&file)?,
                executable,
            )?;
        } else if let Some((object, mode, true)) = witness {
            facts.aliases.insert(target.into(), (object, mode));
        }
        Ok(())
    }
}

pub(super) fn lay<'a, F: Fs>(
    caps: &PrefixCaps<'_, F>,
    staged: &F::Dir,
    package: &F::Dir,
    layout: &Layout,
    prefix: &[u8],
    part: &Part<'a>,
    facts: &mut StageFacts<'a>,
) -> Result<(), PrefixError> {
    let fs = caps.fs;
    let laying = Laying {
        fs,
        staged_root: staged,
        layout,
        prefix,
        part,
    };
    laying.lay_dir(package, staged, "", "", facts)?;
    if layout.python.is_some() && !layout.entry_points.is_empty() {
        let bin = ensure_child_dir(fs, staged, &Name::new("bin")?)?;
        for entry in &layout.entry_points {
            let Some((command, target)) = entry.split_once('=') else {
                continue;
            };
            let Some((module, function)) = target.trim().split_once(':') else {
                continue;
            };
            let (command, module, function) = (command.trim(), module.trim(), function.trim());
            let python = format!("{}/bin/python", String::from_utf8_lossy(prefix));
            let script = format!(
                "#!{python}\n# -*- coding: utf-8 -*-\nimport re\nimport sys\nfrom {module} import {function}\nif __name__ == '__main__':\n    sys.argv[0] = re.sub(r'(-script\\.pyw?|\\.exe)?$', '', sys.argv[0])\n    sys.exit({function}())\n"
            );
            let name = Name::new(command)?;
            if !facts.aliases.is_empty() {
                facts.aliases.remove(&Path::new("bin").join(command));
            }
            write_new(fs, &bin, &name, script.as_bytes(), true)?;
        }
    }
    Ok(())
}
