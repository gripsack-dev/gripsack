//! Spec: docs/spec/manifest.md
//!
//! The short form `"KIND:LOCATION[@VERSION]"` and the table form of one tool
//! are the same tool.

mod support;

use gripsack_manifest::model::{Source, Tool};
use gripsack_manifest::names::ToolName;
use gripsack_manifest::spec::{SpecDigest, digest};
use support::{Rng, must_read};

/// The one tool `t` of a file, and its spec digest.
fn tool(defaults: &str, declaration: &str) -> (Tool, SpecDigest) {
    let manifest = must_read(&format!("{defaults}[tools]\nt = {declaration}\n"));
    let tool = manifest
        .tools()
        .get(&ToolName::new("t").unwrap())
        .unwrap()
        .value
        .clone();
    let spec = digest(&manifest, &ToolName::new("t").unwrap(), &tool);
    (tool, spec)
}

const PAIRS: &[(&str, &str)] = &[
    (
        "\"github:BurntSushi/ripgrep\"",
        "{ github = \"BurntSushi/ripgrep\" }",
    ),
    (
        "\"github:sharkdp/bat@0.25\"",
        "{ github = \"sharkdp/bat\", version = \"0.25\" }",
    ),
    (
        "\"github:sharkdp/bat@0.25\"",
        "{ version = \"0.25\", github = \"sharkdp/bat\" }",
    ),
    ("\"conda:python\"", "{ conda = \"python\" }"),
    (
        "\"conda:python@3.13\"",
        "{ conda = \"python\", version = \"3.13\" }",
    ),
    (
        "\"conda:python@>=3.12,<3.14\"",
        "{ conda = \"python\", version = \">=3.12,<3.14\" }",
    ),
    (
        "\"git:https://github.com/tmux-plugins/tpm\"",
        "{ git = \"https://github.com/tmux-plugins/tpm\" }",
    ),
    (
        "\"git:https://github.com/tmux-plugins/tpm@v3.1.0\"",
        "{ git = \"https://github.com/tmux-plugins/tpm\", version = \"v3.1.0\" }",
    ),
    (
        "\"git:ssh://git@git.corp.example/team/tool@release/1.0\"",
        "{ git = \"ssh://git@git.corp.example/team/tool\", version = \"release/1.0\" }",
    ),
    (
        "\"git:ssh://git@git.corp.example/team/tool\"",
        "{ git = \"ssh://git@git.corp.example/team/tool\" }",
    ),
    (
        "\"url:https://example.org/jq-1.8.1/jq-linux-amd64\"",
        "{ url = \"https://example.org/jq-1.8.1/jq-linux-amd64\" }",
    ),
    (
        "\"url:https://example.org/a@b/tool.tar.gz\"",
        "{ url = \"https://example.org/a@b/tool.tar.gz\" }",
    ),
    ("\"path:vendor/scripts\"", "{ path = \"vendor/scripts\" }"),
    ("\"path:vendor/a@b\"", "{ path = \"vendor/a@b\" }"),
];

// claim: MAN-4
#[test]
fn short_equals_table() {
    for defaults in ["", "[defaults]\nlibc = \"gnu\"\nglibc = \"2.28\"\n"] {
        for (short, table) in PAIRS {
            assert_eq!(
                tool(defaults, short),
                tool(defaults, table),
                "{short} and {table}"
            );
        }
    }

    // Generated: any owner, repository, package and version the grammar has.
    let mut rng = Rng::new(0x6d61_6e34);
    let word = |rng: &mut Rng, first: &[u8], rest: &[u8]| -> String {
        let mut word = String::from(*rng.pick(first) as char);
        word.extend((0..rng.below(10)).map(|_| *rng.pick(rest) as char));
        word
    };
    const ALNUM: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    const LOWER: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    for _ in 0..2000 {
        let version = rng
            .chance(2)
            .then(|| word(&mut rng, b"0123456789v", b"0123456789.abrc-+_"));
        let (kind, location) = match rng.below(3) {
            0 => {
                let owner = word(&mut rng, ALNUM, b"abcXYZ019-_");
                let repo = word(&mut rng, ALNUM, b"abcXYZ019-_.");
                ("github", format!("{owner}/{repo}"))
            }
            1 => ("conda", word(&mut rng, LOWER, b"abcxyz019-_.")),
            _ => (
                "git",
                format!(
                    "https://{}.example/{}",
                    word(&mut rng, LOWER, LOWER),
                    word(&mut rng, ALNUM, b"abc/XYZ019-_.")
                ),
            ),
        };
        let odd_ref = version
            .as_ref()
            .is_some_and(|version| version.contains(".."));
        if location.contains("//") && kind != "git" || location.ends_with('/') || odd_ref {
            continue;
        }
        let (short, table) = match &version {
            Some(version) => (
                format!("\"{kind}:{location}@{version}\""),
                format!("{{ {kind} = \"{location}\", version = \"{version}\" }}"),
            ),
            None => (
                format!("\"{kind}:{location}\""),
                format!("{{ {kind} = \"{location}\" }}"),
            ),
        };
        let (short_tool, short_spec) = tool("", &short);
        let (table_tool, table_spec) = tool("", &table);
        assert_eq!(short_tool, table_tool, "{short} and {table}");
        assert_eq!(short_spec, table_spec, "{short} and {table}");
        assert_eq!(
            short_tool.version.as_ref().map(|v| v.as_str()),
            version.as_deref(),
            "{short}"
        );
    }
}

#[test]
fn the_short_form_names_a_source_and_a_version_and_nothing_else() {
    let (tool, _) = tool("", "\"github:BurntSushi/ripgrep@14\"");
    let Source::Github { host, owner, repo } = &tool.source else {
        panic!("{tool:?}");
    };
    assert_eq!(
        (host, owner.as_str(), repo.as_str()),
        (&None, "BurntSushi", "ripgrep")
    );
    assert_eq!(tool.version.unwrap().as_str(), "14");
    assert_eq!((tool.asset, tool.bin, tool.glibc), (None, None, None));
    assert!(tool.with.is_empty() && tool.channels.is_empty());
}

#[test]
fn a_git_ref_follows_the_last_at_sign_of_the_path() {
    let (with_user, _) = tool("", "\"git:ssh://git@git.corp.example/team/tool\"");
    assert_eq!(with_user.version, None);
    let (with_ref, _) = tool("", "\"git:ssh://git@git.corp.example/team/tool@main\"");
    assert_eq!(with_ref.version.unwrap().as_str(), "main");
    assert_eq!(with_ref.source, with_user.source);
}
