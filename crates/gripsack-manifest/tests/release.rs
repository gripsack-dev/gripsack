//! Spec: docs/spec/authoring.md
//!
//! The workspace without some destinations (`release_paths`), and the keys
//! `grip adopt --patch` takes.

use gripsack_manifest::diag::{Code, CommandCode, FileId, Report};
use gripsack_manifest::edit::{ReleaseEdit, parse_key, release_paths};
use gripsack_manifest::home::{Leaf, WorkspaceListing};
use gripsack_manifest::lock::Lock;
use gripsack_manifest::names::EnvName;

const FILES: [&str; 6] = [
    "home/.a",
    "home/.dir/b",
    "home.work/.a",
    "files/c",
    "files/tree/x",
    "files/tree/y",
];

fn listing() -> WorkspaceListing {
    let mut listing = WorkspaceListing::default();
    listing.home_dir(b"home.work".to_vec());
    for path in FILES {
        listing.leaf(path.as_bytes().to_vec(), Leaf::File { executable: false });
    }
    listing
}

fn release(text: &str, env: Option<&str>, asked: &str) -> Result<ReleaseEdit, Report> {
    let env = env.map(|name| EnvName::new(name).unwrap());
    let below = format!("{asked}/");
    release_paths(
        FileId(0),
        text,
        &Lock::default(),
        env.as_ref(),
        &listing(),
        &|destination| destination.as_str() == asked || destination.as_str().starts_with(&below),
    )
}

fn gone(edit: &ReleaseEdit) -> Vec<(String, Option<String>)> {
    edit.released
        .iter()
        .map(|gone| {
            (
                gone.destination.to_string(),
                gone.file.as_ref().map(ToString::to_string),
            )
        })
        .collect()
}

const TEXT: &str = "\
# dotfiles
[tools]

[files]
\"~/.a\" = \"copy\"   # mine
# the one of c
\"~/.c\" = { block = \"files/c\" }
\"~/tree\" = { copy = \"files/tree\" }

[files.\"~/.d\"]
seed = \"files/c\"

[environments.work.files]
\"~/.c\" = { copy = \"files/c\" }
\"~/.e\" = { absent = true }
";

// claim: EDIT-5
#[test]
fn an_entry_goes_with_its_lines_and_nothing_else() {
    for (env, asked, lines, files) in [
        (None, "~/.c", "\"~/.c\" = { block = \"files/c\" }\n", vec![]),
        (
            None,
            "~/tree",
            "\"~/tree\" = { copy = \"files/tree\" }\n",
            vec![],
        ),
        // The rule, and then the file it was for.
        (
            None,
            "~/.a",
            "\"~/.a\" = \"copy\"   # mine\n",
            vec!["home/.a"],
        ),
        (None, "~/.dir", "", vec!["home/.dir/b"]),
        (
            Some("work"),
            "~/.e",
            "\"~/.e\" = { absent = true }\n",
            vec![],
        ),
    ] {
        let edit = release(TEXT, env, asked).unwrap();
        assert_eq!(edit.text, TEXT.replacen(lines, "", 1), "{asked}");
        assert_eq!(edit.changed, !lines.is_empty(), "{asked}");
        let left: Vec<String> = gone(&edit)
            .into_iter()
            .filter_map(|(_, file)| file)
            .collect();
        assert_eq!(left, files, "{asked}");
    }
    // A table of its own.
    let edit = release(TEXT, None, "~/.d").unwrap();
    assert!(!edit.text.contains("~/.d"), "{}", edit.text);
    assert!(gripsack_manifest::read(FileId(0), &edit.text).is_ok());
}

// claim: EDIT-5
#[test]
fn every_layer_that_gives_the_path_lets_it_go() {
    let edit = release(TEXT, Some("work"), "~/.c").unwrap();
    assert!(!edit.text.contains("~/.c"), "{}", edit.text);
    assert_eq!(gone(&edit).len(), 2);
    let edit = release(TEXT, Some("work"), "~/.a").unwrap();
    let files: Vec<_> = gone(&edit)
        .into_iter()
        .filter_map(|(_, file)| file)
        .collect();
    assert_eq!(files, ["home.work/.a", "home/.a"]);
    // Nothing gives it: nothing changes.
    let edit = release(TEXT, None, "~/.none").unwrap();
    assert!(!edit.changed && edit.released.is_empty() && edit.text == TEXT);
}

// claim: EDIT-5
#[test]
fn what_no_line_says_is_refused() {
    let codes = |report: &Report| -> Vec<Code> {
        report
            .diagnostics()
            .iter()
            .map(|found| found.code)
            .collect()
    };
    let report = release(TEXT, None, "~/tree/x").unwrap_err();
    assert_eq!(codes(&report), [Code::Command(CommandCode::ReleaseRefused)]);
    let help = report.diagnostics()[0].help.clone().unwrap();
    assert!(help.contains("add `x` to `exclude`"), "{help}");

    let inline =
        "[tools]\n[environments]\nwork = { files = { \"~/.c\" = { copy = \"files/c\" } } }\n";
    let report = release(inline, Some("work"), "~/.c").unwrap_err();
    assert_eq!(
        codes(&report),
        [Code::Command(CommandCode::UneditableTable)]
    );
}

// claim: ADOPT-6
#[test]
fn a_key_is_written_as_the_file_writes_it() {
    let key = |raw: &str| parse_key(raw).map_err(|why| why.code);
    assert_eq!(key("theme"), Ok(vec!["theme".to_owned()]));
    assert_eq!(key("a.b"), Ok(vec!["a".to_owned(), "b".to_owned()]));
    assert_eq!(key("a.\"b.c\""), Ok(vec!["a".to_owned(), "b.c".to_owned()]));
    for raw in ["", "a b", "a = 1\nb", "a.", "[a]", "a = 1 #"] {
        assert_eq!(
            key(raw),
            Err(Code::Command(CommandCode::AdoptRefused)),
            "{raw:?}"
        );
    }
}
