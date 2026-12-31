//! Spec: docs/spec/patch.md
//!
//! Changing some keys of a document and no other byte.

#![expect(clippy::expect_used, reason = "tests")]

use gripsack_manifest::document::{Change, Fault, Format, Tree, edited, read, shown};

fn path(names: &[&str]) -> Vec<String> {
    names.iter().map(|&name| name.to_owned()).collect()
}

fn set(names: &[&str], value: &str) -> Change {
    Change {
        path: path(names),
        value: Some(value.to_owned()),
    }
}

fn unset(names: &[&str]) -> Change {
    Change {
        path: path(names),
        value: None,
    }
}

/// One change makes `after` of `before`.
#[track_caller]
fn turns(format: Format, before: &str, change: Change, after: &str) {
    assert_eq!(edited(format, before, &[change]).as_deref(), Ok(after));
}

/// The key comes and goes, and the text is what it was.
#[track_caller]
fn comes_and_goes(format: Format, before: &str, names: &[&str], value: &str) {
    let held = edited(format, before, &[set(names, value)]).expect("set");
    let back = edited(format, &held, &[unset(names)]).expect("unset");
    assert_eq!(back, before, "over {held:?}");
}

const SETTINGS: &str = "// my settings
{
  \"theme\": \"dark\", // at night
  /* sizes */
  \"editor.fontSize\": 14,
  \"files\": {
    \"exclude\": [\"a\", \"b\"],
  },
}
";

// claim: PAT-1
#[test]
fn a_json_key_changes_and_the_comments_stay() {
    let json = Format::Json;
    let dark = "\"dark\", // at night";
    turns(
        json,
        SETTINGS,
        set(&["theme"], "\"amber\""),
        &SETTINGS.replace(dark, "\"amber\", // at night"),
    );
    turns(
        json,
        SETTINGS,
        set(&["files", "exclude"], "[\"c\"]"),
        &SETTINGS.replace("[\"a\", \"b\"]", "[\"c\"]"),
    );
    turns(
        json,
        SETTINGS,
        unset(&["editor.fontSize"]),
        &SETTINGS.replace("  \"editor.fontSize\": 14,\n", ""),
    );
    turns(
        json,
        SETTINGS,
        set(&["files", "eol"], "\"\\n\""),
        &SETTINGS.replace("\"b\"],\n", "\"b\"],\n    \"eol\": \"\\n\",\n"),
    );
    turns(json, "{\"a\": 1, \"b\": 2}", unset(&["a"]), "{\"b\": 2}");
    turns(json, "{\"a\": 1, \"b\": 2}", unset(&["b"]), "{\"a\": 1}");
    turns(
        json,
        "{\n\t\"a\": 1\n}\n",
        set(&["b", "c"], "true"),
        "{\n\t\"a\": 1,\n\t\"b\": {\"c\": true}\n}\n",
    );
}

const CONFIG: &str = "# mine
theme = 'dark'   # at night

[editor]
  size = 14
lines = [
  '[not]', # a header
  'a = b',
]

[editor.font]
name = \"\"\"
[neither]
\"\"\"

[[rule]]
size = 1
";

// claim: PAT-1
#[test]
fn a_toml_key_changes_and_the_comments_stay() {
    let toml = Format::Toml;
    turns(
        toml,
        CONFIG,
        set(&["theme"], "\"amber\""),
        &CONFIG.replace("'dark'", "\"amber\""),
    );
    turns(
        toml,
        CONFIG,
        set(&["editor", "size"], "15"),
        &CONFIG.replace("14", "15"),
    );
    turns(
        toml,
        CONFIG,
        unset(&["editor", "lines"]),
        &CONFIG.replace("lines = [\n  '[not]', # a header\n  'a = b',\n]\n", ""),
    );
    turns(
        toml,
        CONFIG,
        set(&["editor", "tab"], "2"),
        &CONFIG.replace("  'a = b',\n]\n", "  'a = b',\n]\ntab = 2\n"),
    );
    turns(
        toml,
        CONFIG,
        set(&["new"], "1"),
        &CONFIG.replace("at night\n", "at night\nnew = 1\n"),
    );
    turns(
        toml,
        CONFIG,
        set(&["ui", "bar", "on"], "true"),
        &format!("{CONFIG}\n[ui.bar]\non = true\n"),
    );
    // A table written with dotted keys takes a dotted key.
    turns(
        toml,
        "a.b = 1\n",
        set(&["a", "c"], "2"),
        "a.b = 1\na.c = 2\n",
    );
    // An inline table is edited in place.
    turns(
        toml,
        "a = { b = 1, c = '}' }\n",
        set(&["a", "d"], "2"),
        "a = { b = 1, c = '}', d = 2 }\n",
    );
    turns(
        toml,
        "a = { b = 1, c = '}' }\n",
        unset(&["a", "b"]),
        "a = { c = '}' }\n",
    );
}

const GIT: &str = "; mine
[user]
\tname = Some One
[remote \"origin\"]
\tfetch = +refs/heads/*
\tfetch = +refs/tags/*
[core]
\tbare
\teditor = vi \\
  -R
";

// claim: PAT-1
#[test]
fn an_ini_key_changes_and_the_rest_stays() {
    let ini = Format::Ini;
    turns(
        ini,
        GIT,
        set(&["user", "name"], "Other"),
        &GIT.replace("Some One", "Other"),
    );
    turns(
        ini,
        GIT,
        set(&["user", "signingkey"], "K"),
        &GIT.replace("Some One\n", "Some One\n\tsigningkey = K\n"),
    );
    turns(
        ini,
        GIT,
        set(&["pull", "rebase"], "true"),
        &format!("{GIT}\n[pull]\nrebase = true\n"),
    );
    turns(ini, "a=1\n", set(&["b"], "2"), "a=1\nb=2\n");
    turns(ini, "a =\n", set(&["a"], "2"), "a = 2\n");
    // A value that goes on in the next line can go and come back.
    turns(
        ini,
        GIT,
        set(&["core", "editor"], "ed"),
        &GIT.replace("vi \\\n  -R", "ed"),
    );
    turns(
        ini,
        &GIT.replace("vi \\\n  -R", "ed"),
        set(&["core", "editor"], "vi \\\n-R"),
        &GIT.replace("  -R", "-R"),
    );
    // What one line does not hold is not changed.
    for names in [["remote \"origin\"", "fetch"], ["core", "bare"]] {
        assert_eq!(
            edited(ini, GIT, &[set(&names, "x")]),
            Err(Fault::NoPlace(path(&names))),
        );
    }
}

// claim: PAT-1
#[test]
fn a_key_that_comes_and_goes_leaves_the_bytes_as_they_were() {
    for before in [
        SETTINGS,
        "{\n  \"a\": 1\n}\n",
        "{\"a\": 1}",
        "{\r\n  \"a\": 1\r\n}\r\n",
    ] {
        comes_and_goes(Format::Json, before, &["new"], "1");
        comes_and_goes(Format::Json, before, &["new", "below"], "1");
    }
    comes_and_goes(Format::Json, SETTINGS, &["files", "new"], "1");
    for before in [
        CONFIG,
        "",
        "a = 1",
        "a = 1\n",
        "a = 1\r\n",
        "[a]\nb = 1\n\n[c]\nd = 1\n",
    ] {
        if before != "a = 1" {
            comes_and_goes(Format::Toml, before, &["new"], "1");
            comes_and_goes(Format::Toml, before, &["new", "below"], "1");
        }
    }
    comes_and_goes(Format::Toml, CONFIG, &["editor", "font", "new"], "1");
    for before in [GIT, "", "a = 1\n", "[s]\na=1\n\n[t]\nb=1\n"] {
        comes_and_goes(Format::Ini, before, &["new"], "1");
        comes_and_goes(Format::Ini, before, &["new", "below"], "1");
    }
}

// claim: PAT-2
#[test]
fn a_document_that_cannot_be_read_or_changed_is_refused() {
    for (format, text) in [
        (Format::Json, "{\"a\": 1"),
        (Format::Json, "{\"a\": 1, \"a\": 2}"),
        (Format::Json, "{\"a\": 01}"),
        (Format::Json, "{a: 1}"),
        (Format::Json, "{} {}"),
        (Format::Json, "{\"a\": \"\\ud800\"}"),
        (Format::Json, "/* {}"),
        (Format::Toml, "a = 1\na = 2\n"),
        (Format::Toml, "a = \n"),
        (Format::Ini, "a = 1\n[a]\nb = 1\n"),
    ] {
        for change in [set(&["b"], "1"), unset(&["b"])] {
            let found = edited(format, text, &[change]);
            assert!(matches!(found, Err(Fault::Syntax(_))), "{text}: {found:?}");
        }
    }
    let deep = "[".repeat(100_000);
    assert!(matches!(read(Format::Json, &deep), Err(Fault::Syntax(_))));
    assert_eq!(
        edited(Format::Json, "{\"a\": 1}", &[set(&["a", "b"], "1")]),
        Err(Fault::NotATable(path(&["a"]))),
    );
    assert_eq!(
        edited(Format::Toml, "[[a]]\nb = 1\n", &[set(&["a", "b"], "1")]),
        Err(Fault::NotATable(path(&["a"]))),
    );
    assert_eq!(
        edited(Format::Json, "[1]", &[set(&["a"], "1")]),
        Err(Fault::NotATable(Vec::new())),
    );
}

/// A small generator: the same documents on every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        let index = usize::try_from(self.roll(from.len() as u64)).expect("small");
        from.get(index).copied().expect("in range")
    }
}

const NAMES: [&str; 5] = ["a", "b", "c d", "e.f", "\"g"];

// claim: PAT-1
#[test]
fn any_run_of_changes_does_what_it_says_and_nothing_else() {
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    for round in 0..3000u32 {
        let (format, seed) = match round % 3 {
            0 => (
                Format::Json,
                dice.pick(&["", "{}", SETTINGS, "{\"a\": {\"b\": 1}}"]),
            ),
            1 => (
                Format::Toml,
                dice.pick(&["", CONFIG, "a.b = 1\n[c]\n", "a = { b = 1 }\n"]),
            ),
            _ => (Format::Ini, dice.pick(&["", GIT, "[a]\n[b]\n", "b: 1"])),
        };
        let mut text = seed.to_owned();
        let mut wanted = read(format, seed).expect("seed");
        for _ in 0..8 {
            let deepest = if format == Format::Ini { 2 } else { 3 };
            let names: Vec<String> = (0..=dice.roll(deepest))
                .map(|_| match format {
                    Format::Ini => dice.pick(&["a", "b", "c d"]).to_owned(),
                    Format::Json | Format::Toml => dice.pick(&NAMES).to_owned(),
                })
                .collect();
            let value = match dice.roll(3) {
                0 => None,
                1 => Some("7".to_owned()),
                _ => Some("\"x # ; , } y\"".to_owned()),
            };
            let change = Change {
                path: names.clone(),
                value: value.clone(),
            };
            match edited(format, &text, &[change]) {
                Ok(next) => {
                    match value {
                        Some(value) => wanted.set(&names, Tree::Leaf(value)).expect("a place"),
                        None => wanted.remove(&names),
                    }
                    let found = read(format, &next).expect("readable");
                    assert_eq!(
                        found.pruned(),
                        wanted.pruned(),
                        "{} in {text:?}",
                        shown(&names)
                    );
                    text = next;
                }
                // A header or a section above a leaf, and a leaf above a key.
                Err(Fault::NotATable(_)) => {}
                Err(Fault::NoPlace(_)) => {
                    let table = matches!(wanted.get(&names), Ok(Some(Tree::Table(_))));
                    assert!(
                        table,
                        "no place for {} = {value:?} in {text:?}",
                        shown(&names)
                    );
                }
                Err(Fault::Syntax(why)) => {
                    assert_eq!(format, Format::Ini, "{why}: {text:?}");
                }
            }
        }
    }
}
