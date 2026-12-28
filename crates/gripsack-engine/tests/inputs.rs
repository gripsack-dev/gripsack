//! Spec: docs/spec/deploy.md
//!
//! `deploy::inputs` (`WorkspaceCache`, `hook_merkle`, `compute_hook`) on a `MemFs`:
//! single-pass confined workspace walk, canonical Merkle digest stability,
//! `.git` and state-directory exclusions, link/literal-dir refusals, and
//! host-path-independent `gripsack-hook-v2` identity (`#795`, `#814`).

mod support;

use gripsack_engine::deploy::inputs::{WorkspaceCache, atom_digest, hook_merkle};
use gripsack_engine::port::{Fs, MemFs};
use gripsack_engine::store::Sha256;
use gripsack_kernel::inputs::InputKind;
use gripsack_manifest::names::Glob;
use std::path::Path;
use support::name;
use support::world::{STATE, WORKSPACE, dir, file};

const BASE: Sha256 = Sha256::from_bytes([7; 32]);

fn ws(path: &str) -> String {
    format!("{WORKSPACE}/{path}")
}

fn globs(patterns: &[&str]) -> Vec<Glob> {
    patterns
        .iter()
        .map(|text| Glob::path(text).unwrap())
        .collect()
}

fn split_all(patterns: &[&str]) -> Vec<Vec<Vec<u8>>> {
    patterns
        .iter()
        .map(|p| p.split('/').map(|c| c.as_bytes().to_vec()).collect())
        .collect()
}

fn digest_workspace(fs: &MemFs, state: &str, patterns: &[&str]) -> std::io::Result<Sha256> {
    let cache = WorkspaceCache::scan_globs(
        fs,
        Path::new(WORKSPACE),
        Path::new(state),
        &split_all(patterns),
    )?;
    let gs = globs(patterns);
    let refs: Vec<&Glob> = gs.iter().collect();
    let mut atoms = vec![atom_digest(InputKind::Script, b"", BASE.as_bytes())];
    for (path, sha) in cache.select(&refs) {
        atoms.push(atom_digest(
            InputKind::WorkspaceFile,
            path.as_bytes(),
            sha.as_bytes(),
        ));
    }
    Ok(hook_merkle(&atoms).0)
}

fn of(fs: &MemFs, patterns: &[&str]) -> std::io::Result<Sha256> {
    digest_workspace(fs, STATE, patterns)
}

/// A workspace with settings, two fragments and an unrelated file.
fn world() -> MemFs {
    let fs = MemFs::new();
    dir(&fs, STATE);
    file(&fs, &ws("inputs/settings.json"), b"{}\n", 0o644);
    file(&fs, &ws("inputs/fragments/a.json"), b"a\n", 0o644);
    file(&fs, &ws("inputs/fragments/b.json"), b"b\n", 0o644);
    file(&fs, &ws("README.md"), b"readme\n", 0o644);
    fs
}

const WATCH: [&str; 2] = ["inputs/settings.json", "inputs/fragments/**"];

#[test]
fn empty_workspace_globs_produce_base_merkle_root() {
    let fs = world();
    let empty = of(&fs, &[]).unwrap();
    let no_match = of(&fs, &["config/*.toml"]).unwrap();
    assert_eq!(empty, no_match);
    file(&fs, &ws("config/app.toml"), b"x = 1\n", 0o644);
    assert_ne!(of(&fs, &["config/*.toml"]).unwrap(), no_match);
}

#[test]
fn an_edit_an_addition_a_removal_and_a_rename_change_it() {
    let fs = world();
    let before = of(&fs, &WATCH).unwrap();
    assert_ne!(before, of(&fs, &[]).unwrap());

    file(&fs, &ws("inputs/settings.json"), b"{\"a\": 1}\n", 0o644);
    let edited = of(&fs, &WATCH).unwrap();
    assert_ne!(edited, before);

    file(&fs, &ws("inputs/fragments/c.json"), b"c\n", 0o644);
    let added = of(&fs, &WATCH).unwrap();
    assert_ne!(added, edited);

    let fragments = dir(&fs, &ws("inputs/fragments"));
    fs.unlink(&fragments, &name("c.json")).unwrap();
    assert_eq!(of(&fs, &WATCH).unwrap(), edited);

    fs.unlink(&fragments, &name("b.json")).unwrap();
    file(&fs, &ws("inputs/fragments/renamed.json"), b"b\n", 0o644);
    assert_ne!(of(&fs, &WATCH).unwrap(), edited);
}

#[test]
fn unrelated_files_modes_order_and_spelling_do_not() {
    let fs = world();
    let before = of(&fs, &WATCH).unwrap();
    file(&fs, &ws("README.md"), b"changed\n", 0o644);
    file(&fs, &ws("inputs/other.txt"), b"x\n", 0o644);
    // The same bytes written again, with another mode.
    file(&fs, &ws("inputs/settings.json"), b"{}\n", 0o600);
    assert_eq!(of(&fs, &WATCH).unwrap(), before);
    assert_eq!(
        of(
            &fs,
            &[
                "inputs/fragments/**",
                "inputs/settings.json",
                "inputs/settings.json"
            ]
        )
        .unwrap(),
        before
    );
    assert_eq!(
        of(&fs, &["inputs/settings.json", "inputs/fragments/*.json"]).unwrap(),
        before
    );
}

#[test]
fn git_and_the_state_directory_are_never_searched() {
    let fs = MemFs::new();
    let state = ws(".state");
    dir(&fs, &state);
    file(&fs, &ws("a.txt"), b"a\n", 0o644);
    let at = |fs: &MemFs| digest_workspace(fs, &state, &["**"]).unwrap();
    let before = at(&fs);
    file(&fs, &ws(".git/HEAD"), b"ref: refs/heads/main\n", 0o644);
    file(&fs, &ws(".state/hooks/setup"), b"digest\n", 0o644);
    file(&fs, &ws("sub/.git/index"), b"index\n", 0o644);
    assert_eq!(at(&fs), before);
    // A dotfile is an input like any other.
    file(&fs, &ws(".env"), b"x\n", 0o644);
    assert_ne!(at(&fs), before);
}

#[test]
fn a_matched_link_is_refused() {
    let fs = world();
    let inputs = dir(&fs, &ws("inputs"));
    fs.symlink(&inputs, &name("link.json"), Path::new("settings.json"))
        .unwrap();
    let refused = of(&fs, &["inputs/*.json"]).unwrap_err();
    assert!(
        refused.to_string().contains("`inputs/link.json` is a link"),
        "{refused}"
    );
    // A link no glob matches or needs is not looked at.
    assert!(of(&fs, &WATCH).is_ok());
}

#[test]
fn a_link_on_the_literal_path_is_refused_and_one_under_a_wildcard_is_skipped() {
    let fs = world();
    let root = dir(&fs, WORKSPACE);
    fs.symlink(&root, &name("conf"), Path::new("inputs"))
        .unwrap();
    let refused = of(&fs, &["conf/settings.json"]).unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("`conf` is a link, and a hook input path"),
        "{refused}"
    );
    let fragments = dir(&fs, &ws("inputs/fragments"));
    fs.symlink(&fragments, &name("more"), Path::new("/elsewhere"))
        .unwrap();
    assert_eq!(
        of(&fs, &["inputs/fragments/**/*.json"]).unwrap(),
        of(&fs, &["inputs/fragments/*.json"]).unwrap()
    );
}
