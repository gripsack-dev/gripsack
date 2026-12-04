//! Spec: docs/spec/select.md
//!
//! The recorded corpora of `tests/corpus/` against the kernel rule: every row
//! of both `expected.tsv` files must agree.
use gripsack_kernel::glob::Glob;
use gripsack_kernel::select::{Libc, Pick, Request, select};
use gripsack_kernel::tree::{Entry, Kind, commands, strip};
use std::fs;
use std::path::{Path, PathBuf};

fn corpus(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus")
        .join(name)
}

/// The data rows of an `expected.tsv`, split into fields.
fn rows(corpus: &Path) -> Vec<Vec<String>> {
    let text = fs::read_to_string(corpus.join("expected.tsv")).expect("expected.tsv");
    text.lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.split('\t').map(str::to_owned).collect())
        .collect()
}

fn lines(corpus: &Path, release: &str) -> Vec<String> {
    let text = fs::read_to_string(corpus.join(format!("{release}.txt"))).expect("list file");
    text.lines().map(str::to_owned).collect()
}

/// A result in the notation of the `result` column.
fn show(names: &[String], pick: &Pick) -> String {
    match pick {
        Pick::One(i) => names[*i].clone(),
        Pick::None => "NONE".to_owned(),
        Pick::Many(found) => {
            let found: Vec<&str> = found.iter().map(|i| names[*i].as_str()).collect();
            format!("MANY {}", found.join(" "))
        }
    }
}

// claim: SEL-8
#[test]
fn assets() {
    let corpus = corpus("assets");
    let rows = rows(&corpus);
    assert_eq!(rows.len(), 244);
    let mut wrong = Vec::new();
    for row in &rows {
        let (release, result, pin, asset) = (&row[0], &row[3], &row[4], &row[5]);
        let names = lines(&corpus, release);
        let bytes: Vec<Vec<u8>> = names.iter().map(|name| name.clone().into_bytes()).collect();
        let inferred = show(&names, &select(&bytes, &Request::Infer(Libc::Musl)));
        if &inferred != result {
            wrong.push(format!("{release}: inferred {inferred}, recorded {result}"));
        }
        // Where the pick is not the pin, the recorded `asset` line selects the pin.
        if asset != "-" {
            let glob = Glob {
                pattern: asset.clone().into_bytes(),
            };
            let named = show(&names, &select(&bytes, &Request::Named(glob)));
            if &named != pin {
                wrong.push(format!(
                    "{release}: asset = {asset} gives {named}, pinned {pin}"
                ));
            }
        } else if pin != "-" && &inferred != pin {
            wrong.push(format!(
                "{release}: inferred {inferred}, pinned {pin}, and no asset line"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn kind(word: &str) -> Kind {
    match word {
        "dir" => Kind::Dir,
        "program" => Kind::Program,
        "script" => Kind::Script,
        "library" => Kind::Library,
        "other" => Kind::Other,
        unknown => panic!("unknown kind {unknown}"),
    }
}

// claim: TREE-4
#[test]
fn trees() {
    let corpus = corpus("trees");
    let rows = rows(&corpus);
    assert_eq!(rows.len(), 27);
    let mut wrong = Vec::new();
    for row in &rows {
        let (release, want_strip, want_commands) = (&row[0], &row[4], &row[5]);
        let listing = lines(&corpus, release);
        let entries: Vec<Entry> = listing
            .iter()
            .map(|line| {
                let (word, path) = line.split_once('\t').expect("KIND<tab>PATH");
                let path = path
                    .split('/')
                    .map(|part| part.as_bytes().to_vec())
                    .collect();
                Entry {
                    path,
                    kind: kind(word),
                }
            })
            .collect();
        let dropped = strip(&entries);
        let found: Vec<String> = commands(&entries, dropped)
            .iter()
            .map(|i| {
                let parts: Vec<String> = entries[*i].path[dropped..]
                    .iter()
                    .map(|part| String::from_utf8_lossy(part).into_owned())
                    .collect();
                parts.join("/")
            })
            .collect();
        let found = if found.is_empty() {
            "NONE".to_owned()
        } else {
            found.join(" ")
        };
        if &dropped.to_string() != want_strip || &found != want_commands {
            wrong.push(format!(
                "{release}: strip {dropped} commands {found}, recorded {want_strip} and {want_commands}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
