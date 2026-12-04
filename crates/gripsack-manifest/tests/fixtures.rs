//! Spec: docs/spec/manifest.md
//!
//! The example files of the RFC, of machines.md and of the website read
//! clean, and every diagnostic code of the reader has a fixture whose report
//! is checked exactly. `BLESS=1 cargo test -p gripsack-manifest --test fixtures`
//! rewrites the expected reports; read the diff before committing it.

mod support;

use gripsack_manifest::diag::Code;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn fixtures(directory: &str) -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(directory);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&root)
        .unwrap_or_else(|error| panic!("{}: {error}", root.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "toml")
        })
        .collect();
    files.sort();
    files
}

// claim: MAN-6
#[test]
fn rfc_examples() {
    // The RFC's three example files: a project, a first home, the owner's dotfiles.
    let ok = fixtures("ok");
    let names: Vec<_> = ok
        .iter()
        .map(|path| path.file_stem().unwrap().to_str().unwrap())
        .collect();
    for required in ["rfc-project", "rfc-home", "rfc-dotfiles"] {
        assert!(names.contains(&required), "{required}.toml is missing");
    }
    for path in &ok {
        let text = std::fs::read_to_string(path).unwrap();
        if let Err(report) = support::read(&text) {
            panic!(
                "{} does not read:\n{}",
                path.display(),
                support::render(&text, &report)
            );
        }
    }

    // One fixture or more per code, named after it, with its exact report.
    let mut covered = BTreeSet::new();
    let mut stale = Vec::new();
    for path in fixtures("errors") {
        let text = std::fs::read_to_string(&path).unwrap();
        let report = support::read(&text).expect_err(&format!("{} reads", path.display()));
        let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
        let code = report
            .diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.code)
            .find(|code| name.starts_with(&code.to_string()))
            .unwrap_or_else(|| panic!("{name}.toml does not report the code it is named after"));
        for diagnostic in report.diagnostics() {
            assert_eq!(
                diagnostic.code, code,
                "{name}.toml reports another code as well"
            );
            assert!(
                diagnostic.primary.is_some(),
                "{name}.toml: a diagnostic without a span"
            );
        }
        covered.insert(code);
        let rendered = support::render(&text, &report);
        let expected = path.with_extension("expected");
        if std::env::var_os("BLESS").is_some() {
            std::fs::write(&expected, &rendered).unwrap();
        } else if std::fs::read_to_string(&expected).ok().as_deref() != Some(rendered.as_str()) {
            stale.push(format!("{}:\n{rendered}", expected.display()));
        }
    }
    assert!(
        stale.is_empty(),
        "reports differ from the fixtures:\n{}",
        stale.join("\n")
    );
    let reader: BTreeSet<Code> = Code::READER.iter().copied().collect();
    assert_eq!(
        covered, reader,
        "every code of the reader has a fixture, and no other code"
    );
}
