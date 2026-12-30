//! Spec: docs/spec/authoring.md
//!
//! The candidate files under the adopted path, found without following a
//! link.

use crate::port::{FsRead, Name, ObjectKind};
use crate::workspace;
use gripsack_manifest::diag::{Code, CommandCode, Diagnostic};
use gripsack_manifest::home;
use gripsack_manifest::names::Glob;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

#[expect(
    clippy::too_many_arguments,
    reason = "recursive home walk gathers candidates, excludes, and refusal diagnostics together"
)]
pub(super) fn collect_home_targets<F: FsRead>(
    fs: &F,
    abs_path: &Path,
    rel: &str,
    excludes: &[Glob],
    planned_by_dest: &BTreeMap<&str, &home::DestinationPlan>,
    candidates: &mut Vec<(String, PathBuf)>,
    left_out: &mut usize,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let (Some(parent), Some(leaf)) = (abs_path.parent(), abs_path.file_name()) else {
        diagnostics.push(Diagnostic::new(
            Code::Command(CommandCode::AdoptRefused),
            format!("`{}` cannot be adopted", abs_path.display()),
        ));
        return;
    };
    let Ok(leaf_name) = Name::new(leaf) else {
        diagnostics.push(Diagnostic::new(
            Code::Command(CommandCode::AdoptRefused),
            format!("`{}` has an invalid file name", abs_path.display()),
        ));
        return;
    };
    let parent_dir = match workspace::reach(fs, parent) {
        Ok(mut reached) => match reached.dirs.pop() {
            Some(d) => d,
            None => {
                diagnostics.push(
                    Diagnostic::new(
                        Code::Command(CommandCode::AdoptRefused),
                        format!("`~/{rel}` does not exist"),
                    )
                    .help("pass the path of an existing file or directory under `~`"),
                );
                return;
            }
        },
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            diagnostics.push(
                Diagnostic::new(
                    Code::Command(CommandCode::AdoptRefused),
                    format!("`~/{rel}` does not exist"),
                )
                .help("pass the path of an existing file or directory under `~`"),
            );
            return;
        }
        Err(err) => {
            diagnostics.push(Diagnostic::new(
                Code::Command(CommandCode::AdoptRefused),
                format!("cannot inspect `~/{rel}`: {err}"),
            ));
            return;
        }
    };
    let meta = match fs.metadata(&parent_dir, &leaf_name) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            diagnostics.push(
                Diagnostic::new(
                    Code::Command(CommandCode::AdoptRefused),
                    format!("`~/{rel}` does not exist"),
                )
                .help("pass the path of an existing file or directory under `~`"),
            );
            return;
        }
        Err(err) => {
            diagnostics.push(Diagnostic::new(
                Code::Command(CommandCode::AdoptRefused),
                format!("cannot inspect `~/{rel}`: {err}"),
            ));
            return;
        }
    };
    let dest_key = format!("~/{rel}");
    match meta.kind {
        ObjectKind::File => {
            if !planned_by_dest.contains_key(dest_key.as_str()) && home::is_excluded(excludes, rel)
            {
                *left_out = left_out.saturating_add(1);
            } else {
                candidates.push((rel.to_owned(), abs_path.to_path_buf()));
            }
        }
        ObjectKind::Symlink => {
            // If it is already a managed destination, pass it through so `adopt::decide`
            // can classify `Live::Stable` as `Nothing` (already met)!
            if planned_by_dest.contains_key(dest_key.as_str()) {
                candidates.push((rel.to_owned(), abs_path.to_path_buf()));
            } else {
                diagnostics.push(symlink_refusal(fs, &parent_dir, &leaf_name, &dest_key));
            }
        }
        ObjectKind::Other => {
            diagnostics.push(
                Diagnostic::new(
                    Code::Command(CommandCode::AdoptRefused),
                    format!("`{dest_key}` is a special file and cannot be adopted"),
                )
                .help("only regular files can be adopted"),
            );
        }
        ObjectKind::Dir => {
            let dir = match fs.open_dir(&parent_dir, &leaf_name) {
                Ok(d) => d,
                Err(err) => {
                    diagnostics.push(Diagnostic::new(
                        Code::Command(CommandCode::AdoptRefused),
                        format!("cannot read directory `{dest_key}`: {err}"),
                    ));
                    return;
                }
            };
            walk_home_dir(
                fs,
                &dir,
                abs_path,
                rel,
                excludes,
                planned_by_dest,
                candidates,
                left_out,
                diagnostics,
            );
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "recursive home directory walk tracks excludes, candidates, and diagnostics"
)]
fn walk_home_dir<F: FsRead>(
    fs: &F,
    dir: &F::Dir,
    abs_dir: &Path,
    rel_dir: &str,
    excludes: &[Glob],
    planned_by_dest: &BTreeMap<&str, &home::DestinationPlan>,
    candidates: &mut Vec<(String, PathBuf)>,
    left_out: &mut usize,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut names = match fs.read_dir(dir) {
        Ok(n) => n,
        Err(err) => {
            diagnostics.push(Diagnostic::new(
                Code::Command(CommandCode::AdoptRefused),
                format!("cannot read directory `~/{rel_dir}`: {err}"),
            ));
            return;
        }
    };
    names.sort();
    for name in names {
        let Some(text) = name.as_os_str().to_str() else {
            diagnostics.push(Diagnostic::new(
                Code::Command(CommandCode::AdoptRefused),
                format!("non-UTF-8 entry inside `~/{rel_dir}` cannot be adopted"),
            ));
            continue;
        };
        let child_rel = format!("{rel_dir}/{text}");
        let child_abs = abs_dir.join(text);
        let child_dest = format!("~/{child_rel}");
        let meta = match fs.metadata(dir, &name) {
            Ok(m) => m,
            Err(err) => {
                diagnostics.push(Diagnostic::new(
                    Code::Command(CommandCode::AdoptRefused),
                    format!("cannot inspect `{child_dest}`: {err}"),
                ));
                continue;
            }
        };
        let is_excluded = !planned_by_dest.contains_key(child_dest.as_str())
            && home::is_excluded(excludes, &child_rel);
        match meta.kind {
            ObjectKind::Dir => {
                if is_excluded {
                    continue;
                }
                match fs.open_dir(dir, &name) {
                    Ok(sub) => walk_home_dir(
                        fs,
                        &sub,
                        &child_abs,
                        &child_rel,
                        excludes,
                        planned_by_dest,
                        candidates,
                        left_out,
                        diagnostics,
                    ),
                    Err(err) => diagnostics.push(Diagnostic::new(
                        Code::Command(CommandCode::AdoptRefused),
                        format!("cannot read directory `{child_dest}`: {err}"),
                    )),
                }
            }
            ObjectKind::File => {
                if is_excluded {
                    *left_out = left_out.saturating_add(1);
                } else {
                    candidates.push((child_rel, child_abs));
                }
            }
            ObjectKind::Symlink => {
                if is_excluded {
                    *left_out = left_out.saturating_add(1);
                } else if planned_by_dest.contains_key(child_dest.as_str()) {
                    candidates.push((child_rel, child_abs));
                } else {
                    diagnostics.push(symlink_refusal(fs, dir, &name, &child_dest));
                }
            }
            ObjectKind::Other => {
                if is_excluded {
                    *left_out = left_out.saturating_add(1);
                } else {
                    diagnostics.push(
                        Diagnostic::new(
                            Code::Command(CommandCode::AdoptRefused),
                            format!("`{child_dest}` is a special file and cannot be adopted"),
                        )
                        .help("only regular files can be adopted"),
                    );
                }
            }
        }
    }
}

pub(super) fn symlink_refusal<F: FsRead>(
    fs: &F,
    parent: &F::Dir,
    leaf: &Name,
    dest: &str,
) -> Diagnostic {
    let target = fs.read_link(parent, leaf).ok();
    let help = match target {
        Some(t) if t.is_absolute() => format!(
            "symlinks are not adopted as files; to keep an external link add `\"{dest}\" = {{ symlink = \"{}\" }}` under `[files]`",
            t.display()
        ),
        _ => "symlinks are not adopted; adopt the target regular file or create the symlink in `home/` by hand".to_owned(),
    };
    Diagnostic::new(
        Code::Command(CommandCode::AdoptRefused),
        format!("`{dest}` is a symbolic link and cannot be adopted"),
    )
    .help(help)
}
