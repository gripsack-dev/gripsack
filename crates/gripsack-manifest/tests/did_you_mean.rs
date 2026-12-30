//! Spec: docs/spec/manifest.md
//!
//! Did-you-mean help suggestions for typos in `gripsack.toml` and environment
//! selection (`#488`).

use gripsack_manifest::diag::{Code, DeclarationCode, FileCode, Sources, WorkspaceCode};
use gripsack_manifest::lock::Lock;
use gripsack_manifest::names::EnvName;
use gripsack_manifest::read;
use gripsack_manifest::resolve::{HostFacts, resolve};

fn check_errors(text: &str) -> Vec<gripsack_manifest::diag::Diagnostic> {
    let mut sources = Sources::new();
    let file = sources.add("gripsack.toml", text);
    read(file, text)
        .expect_err("expected errors")
        .diagnostics()
        .to_vec()
}

#[test]
fn unknown_key_suggests_nearest_spelling() {
    let diags = check_errors(
        r#"
[tools]
rg = { github = "BurntSushi/ripgrep", verson = "14" }

[home]
keep_generatons = 5
"#,
    );
    assert_eq!(diags.len(), 2);
    assert_eq!(diags[0].code, Code::File(FileCode::UnknownKey));
    assert!(
        diags[0]
            .help
            .as_deref()
            .is_some_and(|h| h.starts_with("did you mean `version`?;")),
        "got: {:?}",
        diags[0].help
    );
    assert_eq!(diags[1].code, Code::File(FileCode::UnknownKey));
    assert!(
        diags[1]
            .help
            .as_deref()
            .is_some_and(|h| h.starts_with("did you mean `keep_generations`?;")),
        "got: {:?}",
        diags[1].help
    );
}

#[test]
fn unknown_top_level_table_suggests_nearest_spelling() {
    let diags = check_errors("[tols]\n");
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0].code, Code::File(FileCode::UnknownKey));
    assert!(
        diags[0]
            .help
            .as_deref()
            .is_some_and(|h| h.starts_with("did you mean `tools`?;")),
        "got: {:?}",
        diags[0].help
    );
}

#[test]
fn unknown_source_suggests_nearest_scheme() {
    let diags = check_errors(
        r#"
[tools]
rg = "githb:BurntSushi/ripgrep"
py = "cnda:python"
other = "npm:fish"
"#,
    );
    assert_eq!(diags.len(), 3);
    assert_eq!(diags[0].code, Code::File(FileCode::UnknownSource));
    assert!(
        diags[0]
            .help
            .as_deref()
            .is_some_and(|h| h.starts_with("did you mean `github:`?;")),
        "got: {:?}",
        diags[0].help
    );
    assert_eq!(diags[1].code, Code::File(FileCode::UnknownSource));
    assert!(
        diags[1]
            .help
            .as_deref()
            .is_some_and(|h| h.starts_with("did you mean `conda:`?;")),
        "got: {:?}",
        diags[1].help
    );
    // `npm:` is too far from any valid scheme: no false suggestion.
    assert_eq!(diags[2].code, Code::File(FileCode::UnknownSource));
    assert!(
        diags[2]
            .help
            .as_deref()
            .is_some_and(|h| !h.contains("did you mean")),
        "got: {:?}",
        diags[2].help
    );
}

#[test]
fn unknown_tool_suggests_transposition_and_refuses_ties() {
    let diags = check_errors(
        r#"
[tools]
cat = "github:a/cat"
bat = "github:a/bat"
ripgrep = "github:BurntSushi/ripgrep"

[files]
"~/.a" = { tool = "ripgre" }
"~/.b" = { tool = "hat" }
"#,
    );
    assert_eq!(diags.len(), 2);
    assert_eq!(
        diags[0].code,
        Code::Declaration(DeclarationCode::UnknownTool)
    );
    assert_eq!(diags[0].help.as_deref(), Some("did you mean `ripgrep`?"));
    // `hat` is distance 1 from both `cat` and `bat` -> tie -> no suggestion.
    assert_eq!(
        diags[1].code,
        Code::Declaration(DeclarationCode::UnknownTool)
    );
    assert_eq!(diags[1].help, None);
}

#[test]
fn unknown_environment_in_extends_and_resolve_suggests_nearest() {
    let diags = check_errors(
        r#"
[environments.work.env]
A = "1"

[environments.laptop]
extends = ["wrok"]
"#,
    );
    assert_eq!(diags.len(), 1);
    assert_eq!(
        diags[0].code,
        Code::Declaration(DeclarationCode::UnknownEnvironment)
    );
    assert_eq!(diags[0].help.as_deref(), Some("did you mean `work`?"));

    let text = "[environments.work.env]\nA = \"1\"\n";
    let mut sources = Sources::new();
    let file = sources.add("gripsack.toml", text);
    let manifest = read(file, text).expect("valid manifest");
    let host = HostFacts::default();
    let asked = EnvName::new("wrok").expect("valid name");
    let err = resolve(&manifest, &Lock::default(), Some(&asked), &host).expect_err("E0402");
    let err = err.diagnostics();
    assert_eq!(err.len(), 1);
    assert_eq!(
        err[0].code,
        Code::Workspace(WorkspaceCode::NoSuchEnvironment)
    );
    assert!(
        err[0]
            .help
            .as_deref()
            .is_some_and(|h| h.starts_with("did you mean `work`?;")),
        "got: {:?}",
        err[0].help
    );
}
