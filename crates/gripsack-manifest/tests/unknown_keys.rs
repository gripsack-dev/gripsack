//! Spec: docs/spec/manifest.md
//!
//! No table is open: a key the RFC's tables do not have is refused with its
//! span, wherever it is written.

mod support;

use gripsack_manifest::diag::{Code, FileCode};
use support::{Rng, covered, diagnostics};

/// Every closed table of the schema: a file with `%` where a key of that
/// table goes, and the keys the table has.
const TABLES: &[(&str, &[&str])] = &[
    (
        "% = 1\n",
        &[
            "schema",
            "name",
            "tool_paths",
            "tools",
            "env",
            "defaults",
            "environments",
            "files",
            "hooks",
            "home",
            "mirrors",
        ],
    ),
    ("[defaults]\n% = 1\n", &["libc", "glibc"]),
    ("[home]\n% = 1\n", &["keep_generations", "exclude", "bin"]),
    (
        "[tools]\nt = { conda = \"t\", % = 1 }\n",
        &[
            "github", "conda", "git", "url", "path", "version", "asset", "host", "bin", "with",
            "channels", "glibc",
        ],
    ),
    (
        "[tools]\nt = { github = \"o/r\", % = 1 }\n",
        &[
            "github", "conda", "git", "url", "path", "version", "asset", "host", "bin", "with",
            "channels", "glibc",
        ],
    ),
    (
        "[environments.e.tools]\nt = { path = \"p\", % = 1 }\n",
        &[
            "github", "conda", "git", "url", "path", "version", "asset", "host", "bin", "with",
            "channels", "glibc",
        ],
    ),
    (
        "[environments.e]\n% = 1\n",
        &[
            "extends",
            "glibc",
            "tools",
            "env",
            "files",
            "hooks",
            "mirrors",
            "bin",
            "activate_in",
        ],
    ),
    (
        "[files]\n\"~/.x\" = { link = \"x\", % = 1 }\n",
        &["link", "copy", "block", "tool", "exclude"],
    ),
    (
        "[files]\n\"~/.x\" = { copy = \"x\", % = 1 }\n",
        &["link", "copy", "block", "tool", "exclude"],
    ),
    (
        "[files]\n\"~/.x\" = { block = \"x\", % = 1 }\n",
        &["link", "copy", "block", "tool"],
    ),
    (
        "[tools]\nt = \"conda:t\"\n[files]\n\"~/.x\" = { tool = \"t\", % = 1 }\n",
        &["link", "copy", "block", "tool", "path", "as"],
    ),
    (
        "[tools]\nt = \"conda:t\"\n[files]\n\"~/.x\" = { tool = \"t\", as = \"copy\", % = 1 }\n",
        &["link", "copy", "block", "tool", "path", "as", "exclude"],
    ),
    (
        "[environments.e.files]\n\"/x\" = { copy = \"x\", % = 1 }\n",
        &["link", "copy", "block", "tool", "exclude"],
    ),
    (
        "[hooks]\nh = { run = \"h.sh\", % = 1 }\n",
        &["run", "env", "inputs"],
    ),
    (
        "[environments.e.hooks]\nh = { run = \"h.sh\", % = 1 }\n",
        &["run", "env", "inputs"],
    ),
    (
        "[tools]\nt = \"conda:t\"\n[env]\nA = { tool = \"t\", % = 1 }\n",
        &[
            "tool", "path", "home", "caller", "set", "prepend", "append", "unset",
        ],
    ),
    (
        "[tools]\nt = \"conda:t\"\n[hooks]\nh = { run = \"h.sh\", env = { A = { tool = \"t\", % = 1 } } }\n",
        &[
            "tool", "path", "home", "caller", "set", "prepend", "append", "unset", "dest",
        ],
    ),
    (
        "[hooks]\nh = { run = \"h.sh\", env = { A = { dest = \"~/.x\", % = 1 } } }\n",
        &[
            "tool", "home", "caller", "set", "prepend", "append", "unset", "dest",
        ],
    ),
    (
        "[env]\nA = \"1\"\n[hooks]\nh = { run = \"h.sh\", inputs = [{ env = \"A\", % = 1 }] }\n",
        &["env", "tool", "hook"],
    ),
    (
        "[tools]\nt = \"conda:t\"\n[hooks]\nh = { run = \"h.sh\", inputs = [{ tool = \"t\", % = 1 }] }\n",
        &["env", "tool", "hook", "path"],
    ),
    (
        "[hooks]\nh = { run = \"h.sh\", inputs = [{ hook = \"h\", % = 1 }] }\n",
        &["env", "tool", "hook"],
    ),
];

/// Keys of the earlier candidate schema, and a few that look plausible.
const STRANGERS: &[&str] = &[
    "schema_version",
    "packages",
    "profiles",
    "workspace",
    "targets",
    "layout",
    "archive_root",
    "target",
    "os",
    "arch",
    "abi",
    "source",
    "repo",
    "commands",
    "ownership",
    "marker",
    "include",
    "trigger",
    "watch",
    "interpreter",
    "body_file",
    "settings",
    "name",
    "description",
    "activate_in",
    "platforms",
    "Tools",
    "TOOLS",
    "tool",
    "envs",
];

fn random_key(rng: &mut Rng) -> String {
    const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyz_-0123456789ABCXYZ";
    (0..1 + rng.below(12))
        .map(|_| *rng.pick(LETTERS) as char)
        .collect()
}

// claim: MAN-3
#[test]
fn every_table_is_closed() {
    let mut rng = Rng::new(0x6d61_6e33);
    for (template, known) in TABLES {
        assert!(
            diagnostics(&template.replace("% = 1", "")).is_empty() || template.starts_with('%'),
            "{template}"
        );
        let random: Vec<String> = (0..200).map(|_| random_key(&mut rng)).collect();
        for key in STRANGERS.iter().map(|key| key.to_string()).chain(random) {
            if known.contains(&key.as_str()) {
                continue;
            }
            let text = template.replace('%', &key);
            let found = diagnostics(&text);
            assert_eq!(found.len(), 1, "{text}{found:#?}");
            assert_eq!(
                found[0].code,
                Code::File(FileCode::UnknownKey),
                "{text}{found:#?}"
            );
            assert_eq!(covered(&text, found[0].primary.unwrap()), key, "{text}");
            assert!(
                found[0].message.contains(&format!("`{key}`")),
                "{text}{found:#?}"
            );
            assert!(found[0].help.is_some(), "{text}");
        }
    }
}

#[test]
fn a_key_of_another_table_is_unknown_here() {
    // Each key is valid somewhere; none is valid in the table it is tried in.
    for (template, known) in TABLES {
        for (_, others) in TABLES {
            for key in others.iter().filter(|key| !known.contains(key)) {
                let text = template.replace('%', key);
                let found = diagnostics(&text);
                assert!(
                    found
                        .iter()
                        .any(|d| d.code == Code::File(FileCode::UnknownKey)
                            && covered(&text, d.primary.unwrap()) == *key),
                    "{text}{found:#?}"
                );
            }
        }
    }
}
