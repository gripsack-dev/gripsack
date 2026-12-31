//! Spec: docs/spec/store.md
//!
//! Command launchers (`#611`, RFC `2026-12-05-command-launchers`): pure `/bin/sh`
//! script rendering, confined in-tree path and executability verification, and
//! deterministic publication as a derived one-command executable tree
//! `store/DIGEST/COMMAND` (`0555`).

use crate::port::{Fs, FsRead, Name, Permissions};
use crate::store::{Area, Home, Sha256, StoreError, object, tree};
use crate::workspace;
use gripsack_manifest::lock::LockedLaunchArg;
use gripsack_manifest::model::Source;
use gripsack_manifest::names::{CommandName, ToolName};
use gripsack_manifest::resolve::{ResolvedLauncher, ResolvedTool};
use std::io;
use std::path::{Path, PathBuf};

/// One fixed argument word handed to the pure `/bin/sh` renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderedWord {
    /// Fixed literal bytes (never containing NUL): a literal argument or an
    /// optional literal prefix joined directly with a resolved absolute path.
    Literal(Vec<u8>),
    /// A path resolved against the invoking process's absolute `HOME` at
    /// launch, optionally preceded by a literal prefix as one argv element.
    Home {
        /// Literal bytes prepended before `$HOME` (may be empty).
        prefix: Vec<u8>,
        /// Relative path under `HOME` (normalized, no leading `/`, no `.`/`..`).
        rel: Vec<u8>,
    },
}

/// Append `bytes` as one POSIX single-quoted word: `'` becomes `'\''`.
/// Safe for every byte sequence without NUL — no shell expansion, word
/// splitting, or globbing can ever occur.
pub fn sh_quote(bytes: &[u8], out: &mut Vec<u8>) {
    out.push(b'\'');
    for &byte in bytes {
        if byte == b'\'' {
            out.extend_from_slice(b"'\\''");
        } else {
            out.push(byte);
        }
    }
    out.push(b'\'');
}

/// Pure `/bin/sh` command launcher renderer (`STORE-23`).
///
/// Emits `#!/bin/sh`, an inline guard that `HOME` is set and starts with `/`
/// whenever any [`RenderedWord::Home`] is present (exiting 126 without
/// creating paths otherwise), and `exec` with separately single-quoted
/// `program`, each fixed argument word, and `"$@"`.
pub fn render(program: &[u8], args: &[RenderedWord]) -> Vec<u8> {
    let mut out = Vec::with_capacity(128);
    out.extend_from_slice(b"#!/bin/sh\n");
    let needs_home = args
        .iter()
        .any(|word| matches!(word, RenderedWord::Home { .. }));
    if needs_home {
        out.extend_from_slice(
            b"case \"${HOME-}\" in\n  /*) ;;\n  *) printf '%s\\n' 'gripsack: HOME must be an absolute path' >&2; exit 126 ;;\nesac\n",
        );
    }
    out.extend_from_slice(b"exec ");
    sh_quote(program, &mut out);
    for arg in args {
        out.push(b' ');
        match arg {
            RenderedWord::Literal(bytes) => sh_quote(bytes, &mut out),
            RenderedWord::Home { prefix, rel } => {
                if !prefix.is_empty() {
                    sh_quote(prefix, &mut out);
                }
                out.extend_from_slice(b"\"${HOME%/}\"");
                let mut slash_rel = Vec::with_capacity(rel.len().saturating_add(1));
                slash_rel.push(b'/');
                slash_rel.extend_from_slice(rel);
                sh_quote(&slash_rel, &mut out);
            }
        }
    }
    out.extend_from_slice(b" \"$@\"\n");
    out
}

/// Resolve the root directory of a resolved tool on disk: `store/TREE` for a
/// store-backed or Conda tool, or `workspace/REL` for an `editable:` tool.
pub fn tool_root(
    tools: &[ResolvedTool],
    name: &ToolName,
    state_path: &Path,
    workspace: &Path,
) -> Result<PathBuf, String> {
    let tool = tools
        .iter()
        .find(|resolved| resolved.name == *name)
        .ok_or_else(|| format!("referenced tool `{name}` is not in this environment"))?;
    if let Some(tree) = tool.tree {
        return Ok(state_path.join("store").join(tree.to_string()));
    }
    match &tool.locked.source {
        Source::Editable(rel) => Ok(workspace.join(rel.as_str())),
        Source::Github { .. }
        | Source::Conda { .. }
        | Source::Git { .. }
        | Source::Url(_)
        | Source::UrlParts(_)
        | Source::Path(_) => Err(format!("tool `{name}` has no store tree")),
    }
}

mod confine;

pub use confine::verify_entry;

/// Render a launcher script and compute its deterministic one-entry executable
/// tree digest (`store/DIGEST/COMMAND`).
///
/// When `verify` is `true`, every referenced tool path is checked inside its
/// tool tree and the program is required to be an executable regular file.
/// When `verify` is `false` (read-only `plan` before remote tools are
/// fetched), verification runs only for tool roots that already exist on disk.
pub fn build_script<F: FsRead>(
    fs: &F,
    command: &CommandName,
    launcher: &ResolvedLauncher,
    tools: &[ResolvedTool],
    state_path: &Path,
    workspace: &Path,
    verify: bool,
) -> Result<(Vec<u8>, Sha256), String> {
    let prog = &launcher.launch.program;
    let prog_root = tool_root(tools, &prog.tool, state_path, workspace)?;
    let prog_path = if verify || workspace::reach(fs, &prog_root).is_ok() {
        verify_entry(fs, &prog_root, &prog.tool, &prog.path, true)?
    } else {
        prog_root.join(prog.path.as_str())
    };

    let mut rendered_args = Vec::with_capacity(launcher.launch.args.len());
    for arg in &launcher.launch.args {
        match arg {
            LockedLaunchArg::Literal(text) => {
                rendered_args.push(RenderedWord::Literal(text.as_bytes().to_vec()));
            }
            LockedLaunchArg::Path { tool, path, prefix } => {
                let root = tool_root(tools, tool, state_path, workspace)?;
                let target = if verify || workspace::reach(fs, &root).is_ok() {
                    verify_entry(fs, &root, tool, path, false)?
                } else {
                    root.join(path.as_str())
                };
                let mut combined = Vec::new();
                if let Some(prefix) = prefix {
                    combined.extend_from_slice(prefix.as_bytes());
                }
                combined.extend_from_slice(target.as_os_str().as_encoded_bytes());
                rendered_args.push(RenderedWord::Literal(combined));
            }
            LockedLaunchArg::Home { path, prefix } => {
                rendered_args.push(RenderedWord::Home {
                    prefix: prefix
                        .as_deref()
                        .map_or_else(Vec::new, |text| text.as_bytes().to_vec()),
                    rel: path.as_str().as_bytes().to_vec(),
                });
            }
        }
    }

    let bytes = render(prog_path.as_os_str().as_encoded_bytes(), &rendered_args);
    let name = Name::new(command.as_str())
        .map_err(|error| format!("invalid launcher command name `{command}`: {error}"))?;
    let digest = tree::digest_of(vec![tree::Entry {
        path: name.as_os_str().as_encoded_bytes().to_vec(),
        node: tree::Node::File {
            executable: true,
            content: Sha256::of(&bytes),
        },
    }]);
    Ok((bytes, digest))
}

/// Materialize and publish a launcher's derived one-command executable tree
/// `store/DIGEST/COMMAND` (`0555`), reusing an already-present object when
/// equal.
pub fn materialize<F: Fs>(
    fs: &F,
    home: &Home<F::Dir>,
    state_path: &Path,
    workspace: &Path,
    command: &CommandName,
    launcher: &ResolvedLauncher,
    tools: &[ResolvedTool],
) -> Result<(Sha256, PathBuf), MaterializeError> {
    let (bytes, digest) = build_script(fs, command, launcher, tools, state_path, workspace, true)
        .map_err(MaterializeError::Invalid)?;
    let path = state_path
        .join("store")
        .join(digest.to_string())
        .join(command.as_str());
    if object::present(&digest, Area::Shared, home, fs).map_err(MaterializeError::Io)? {
        return Ok((digest, path));
    }
    let staged = object::stage(home, fs).map_err(MaterializeError::Io)?;
    let write = || -> io::Result<()> {
        let name = Name::new(command.as_str())?;
        let mut file = fs.create_file(staged.root(), &name, Permissions::new(0o755))?;
        fs.write(&mut file, &bytes)?;
        fs.set_mode(&file, Permissions::new(0o755))?;
        Ok(())
    };
    if let Err(error) = write() {
        object::abandon(staged, home, fs);
        return Err(MaterializeError::Io(error));
    }
    let sealed = object::seal(staged, Some(&digest), home, fs).map_err(MaterializeError::Store)?;
    let published =
        object::publish(sealed, Area::Shared, home, fs).map_err(MaterializeError::Store)?;
    Ok((published, path))
}

/// Failure when materializing a derived command launcher tree.
#[derive(Debug)]
pub enum MaterializeError {
    /// Program missing/non-executable or referenced path missing/escaping (`E0214`).
    Invalid(String),
    /// Store sealing/publication failure.
    Store(StoreError),
    /// Filesystem I/O failure.
    Io(io::Error),
}
