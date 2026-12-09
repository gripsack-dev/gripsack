//! Spec: docs/spec/deploy.md
//!
//! `deploy::watch::digest` on a `MemFs`: what changes a hook's digest and
//! what does not, and what is refused (#608).

mod support;

use gripsack_engine::deploy::watch::digest;
use gripsack_engine::port::{Fs, MemFs};
use gripsack_engine::store::Sha256;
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

fn of(fs: &MemFs, patterns: &[&str]) -> std::io::Result<Sha256> {
    digest(
        fs,
        Path::new(WORKSPACE),
        Path::new(STATE),
        &globs(patterns),
        &BASE,
    )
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
fn no_watch_is_the_hook_digest() {
    let fs = world();
    assert_eq!(of(&fs, &[]).unwrap(), BASE);
}

#[test]
fn an_edit_an_addition_a_removal_and_a_rename_change_it() {
    let fs = world();
    let before = of(&fs, &WATCH).unwrap();
    assert_ne!(before, BASE);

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
fn no_match_is_an_empty_set_and_the_first_match_changes_it() {
    let fs = world();
    let empty = of(&fs, &["config/*.toml"]).unwrap();
    assert_ne!(empty, BASE);
    assert_eq!(of(&fs, &["missing/deeper/**"]).unwrap(), empty);
    file(&fs, &ws("config/app.toml"), b"x = 1\n", 0o644);
    assert_ne!(of(&fs, &["config/*.toml"]).unwrap(), empty);
}

#[test]
fn git_and_the_state_directory_are_never_searched() {
    let fs = MemFs::new();
    let state = ws(".state");
    dir(&fs, &state);
    file(&fs, &ws("a.txt"), b"a\n", 0o644);
    let at = |fs: &MemFs| {
        digest(
            fs,
            Path::new(WORKSPACE),
            Path::new(&state),
            &globs(&["**"]),
            &BASE,
        )
        .unwrap()
    };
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
            .contains("`conf` is a link, and a watched path"),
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
