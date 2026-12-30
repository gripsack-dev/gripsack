//! Spec: docs/spec/authoring.md
//!
//! Unit and round-trip tests for the pure `gripsack.toml` line-splicing editor
//! (`EDIT-1`, `EDIT-2`, `EDIT-3`).

use gripsack_manifest::diag::{Code, CommandCode, FileId};
use gripsack_manifest::edit::{add_tools, parse_spec, remove_tools};
use gripsack_manifest::names::{EnvName, RelPath, ToolName};
use std::collections::BTreeMap;

fn spec(raw: &str, name: Option<&str>) -> gripsack_manifest::edit::ParsedSpec {
    parse_spec(raw, name).unwrap_or_else(|d| panic!("parse_spec({raw:?}) failed: {}", d.message))
}

fn codes(err: &gripsack_manifest::diag::Report) -> Vec<Code> {
    err.diagnostics().iter().map(|d| d.code).collect()
}

// claim: EDIT-1
#[test]
fn model_round_trip() {
    let valid_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ok");
    let mut tested = 0usize;
    for entry in std::fs::read_dir(&valid_dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|s| s.to_str()) != Some("toml") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let old = gripsack_manifest::read(FileId(0), &text).unwrap();

        let s = spec("sharkdp/bat@0.26", Some("fresh-bat"));
        assert_eq!(s.short, "github:sharkdp/bat@0.26");
        assert_eq!(s.name.as_str(), "fresh-bat");

        let added = match add_tools(FileId(0), &text, None, std::slice::from_ref(&s)) {
            Ok(ed) => ed,
            Err(report) if codes(&report) == [Code::Command(CommandCode::UneditableTable)] => {
                continue;
            }
            Err(report) => panic!("{}: unexpected error: {report:?}", path.display()),
        };
        let after_add = gripsack_manifest::read(FileId(0), &added.text).unwrap();
        assert_eq!(after_add.tools().len(), old.tools().len() + 1);
        assert_eq!(
            after_add.tool(&s.name).unwrap().value,
            s.tool,
            "{}",
            path.display()
        );

        let removed = remove_tools(
            FileId(0),
            &added.text,
            &["fresh-bat"],
            &BTreeMap::new(),
            &BTreeMap::new(),
        )
        .unwrap();
        let after_rm = gripsack_manifest::read(FileId(0), &removed.text).unwrap();
        assert_eq!(after_rm.tools().len(), old.tools().len());
        assert!(after_rm.tool(&s.name).is_none());
        tested += 1;
    }
    assert!(tested > 0, "expected valid corpus fixtures");

    // In-place re-pin updates version without changing anything else (#800).
    let base = "\
# keep comment
[tools]
bat = \"github:sharkdp/bat@0.25\"
rg  = { github = \"BurntSushi/ripgrep\", version = \"14.0\" }

[tools.fd]
github = \"sharkdp/fd\"
version = \"9.0\"
";
    let repin_short = add_tools(
        FileId(0),
        base,
        None,
        &[spec("github:sharkdp/bat@0.26", None)],
    )
    .unwrap();
    assert!(repin_short.changed);
    assert_eq!(repin_short.repinned, vec![ToolName::new("bat").unwrap()]);
    assert!(
        repin_short
            .text
            .contains("bat = \"github:sharkdp/bat@0.26\"")
    );
    assert!(repin_short.text.contains("# keep comment"));

    let repin_inline = add_tools(
        FileId(0),
        &repin_short.text,
        None,
        &[spec("github:BurntSushi/ripgrep@14.1", Some("rg"))],
    )
    .unwrap();
    assert!(
        repin_inline
            .text
            .contains(r#"rg  = { github = "BurntSushi/ripgrep", version = "14.1" }"#)
    );

    let repin_sub = add_tools(
        FileId(0),
        &repin_inline.text,
        None,
        &[spec("github:sharkdp/fd@10.2", None)],
    )
    .unwrap();
    assert!(repin_sub.text.contains("version = \"10.2\""));
    let parsed = gripsack_manifest::read(FileId(0), &repin_sub.text).unwrap();
    assert_eq!(
        parsed
            .tool(&ToolName::new("fd").unwrap())
            .unwrap()
            .value
            .version
            .as_ref()
            .unwrap()
            .as_str(),
        "10.2"
    );
}

// claim: EDIT-2
#[test]
fn only_the_line() {
    let aligned = "\
# My dotfiles
[tools]
# fast search
ripgrep = \"github:BurntSushi/ripgrep\"
fd      = \"github:sharkdp/fd\"

# Environment variables
[env]
EDITOR = \"nvim\"
";
    let added = add_tools(FileId(0), aligned, None, &[spec("sharkdp/bat", None)]).unwrap();
    let expected = "\
# My dotfiles
[tools]
# fast search
ripgrep = \"github:BurntSushi/ripgrep\"
fd      = \"github:sharkdp/fd\"
bat     = \"github:sharkdp/bat\"

# Environment variables
[env]
EDITOR = \"nvim\"
";
    assert_eq!(added.text, expected);

    // A name too long to fit the aligned column falls back to single spaces.
    let long = add_tools(
        FileId(0),
        aligned,
        None,
        &[spec("github:owner/very-long-tool-name", None)],
    )
    .unwrap();
    assert!(
        long.text
            .contains("\nvery-long-tool-name = \"github:owner/very-long-tool-name\"\n")
    );
    assert!(long.text.contains("# My dotfiles\n"));
    assert!(
        long.text
            .contains("# Environment variables\n[env]\nEDITOR = \"nvim\"\n")
    );

    // Creating a missing `-e docs` table appends after one blank line and flags `created_env`.
    let docs = EnvName::new("docs").unwrap();
    let with_env = add_tools(
        FileId(0),
        aligned,
        Some(&docs),
        &[spec("conda:python@3.13", None)],
    )
    .unwrap();
    assert!(with_env.created_env);
    assert_eq!(
        with_env.text,
        format!("{aligned}\n[environments.docs.tools]\npython = \"conda:python@3.13\"\n")
    );
}

// claim: EDIT-3
#[test]
fn add_then_remove() {
    let cases = [
        // Starter file with comment inside empty `[tools]`.
        "# starter\n\n[tools]\n# ripgrep = \"github:BurntSushi/ripgrep\"\n",
        // Aligned table with trailing section.
        "[tools]\nripgrep = \"github:BurntSushi/ripgrep\"\nfd      = \"github:sharkdp/fd\"\n\n[env]\nFOO = \"bar\"\n",
        // Unaligned table.
        "[tools]\nrg = \"github:BurntSushi/ripgrep\"\nripgrep-all = \"github:phiresky/ripgrep-all\"\n",
        // Existing named environment table.
        "[tools]\nrg = \"github:BurntSushi/ripgrep\"\n\n[environments.cpp.tools]\ncmake = \"conda:cmake\"\n",
    ];

    for (idx, original) in cases.iter().enumerate() {
        let env = (idx == 3).then(|| EnvName::new("cpp").unwrap());
        let added = add_tools(
            FileId(0),
            original,
            env.as_ref(),
            &[spec("github:sharkdp/bat", None)],
        )
        .unwrap();
        assert_ne!(added.text, *original);
        let removed = remove_tools(
            FileId(0),
            &added.text,
            &["bat"],
            &BTreeMap::new(),
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(removed.text, *original, "case {idx}");
    }

    // Removing a `[tools.NAME]` sub-table deletes its header through the line before the next header.
    let with_sub = "\
[tools]
rg = \"github:BurntSushi/ripgrep\"

[tools.bat]
github = \"sharkdp/bat\"
version = \"0.26\"

[env]
FOO = \"1\"
";
    let rm_sub = remove_tools(
        FileId(0),
        with_sub,
        &["bat"],
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
    .unwrap();
    assert_eq!(
        rm_sub.text,
        "[tools]\nrg = \"github:BurntSushi/ripgrep\"\n\n[env]\nFOO = \"1\"\n"
    );
}

#[test]
fn spec_parsing_and_refusals() {
    // Shorthand + derived names for every supported kind.
    assert_eq!(spec("BurntSushi/Ripgrep", None).name.as_str(), "ripgrep");
    assert_eq!(
        spec("BurntSushi/Ripgrep@14.1", None).short,
        "github:BurntSushi/Ripgrep@14.1"
    );
    assert_eq!(spec("conda:python@3.13", None).name.as_str(), "python");
    assert_eq!(
        spec("git:https://example.org/org/MyTool.git@main", None)
            .name
            .as_str(),
        "mytool"
    );
    assert_eq!(
        spec("path:tools/my-script", None).name.as_str(),
        "my-script"
    );
    assert_eq!(
        spec("url:https://example.org/dl/app.tar.gz", Some("app"))
            .name
            .as_str(),
        "app"
    );

    // E0702: url without --name, unknown kind, bare name, invalid --name.
    for (raw, name) in [
        ("url:https://example.org/app.tar.gz", None),
        ("npm:ripgrep", None),
        ("ripgrep", None),
        ("github:sharkdp/bat", Some("BadName")),
    ] {
        let diag = parse_spec(raw, name).unwrap_err();
        assert_eq!(
            diag.code,
            Code::Command(CommandCode::InvalidToolSpec),
            "{raw:?}"
        );
    }

    // E0703: different source or different environment.
    let base = "[tools]\nbat = \"github:sharkdp/bat\"\n";
    let diff_src = add_tools(FileId(0), base, None, &[spec("github:other/bat", None)]).unwrap_err();
    assert_eq!(
        codes(&diff_src),
        [Code::Command(CommandCode::AlreadyDeclared)]
    );
    let diff_env = add_tools(
        FileId(0),
        base,
        Some(&EnvName::new("docs").unwrap()),
        &[spec("github:sharkdp/bat", None)],
    )
    .unwrap_err();
    assert_eq!(
        codes(&diff_env),
        [Code::Command(CommandCode::AlreadyDeclared)]
    );

    // E0704: unknown tool with did-you-mean.
    let unknown = remove_tools(
        FileId(0),
        "[tools]\nripgrep = \"github:BurntSushi/ripgrep\"\n",
        &["ripgerp"],
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
    .unwrap_err();
    assert_eq!(
        codes(&unknown),
        [Code::Command(CommandCode::UnknownToolToRemove)]
    );
    assert!(
        unknown.diagnostics()[0]
            .help
            .as_deref()
            .unwrap()
            .contains("ripgrep")
    );

    // E0705: referenced by [files], [env], [hooks] (env, inputs, shebang), and launcher.
    let referenced = "\
[tools]
py = \"conda:python\"
bat = \"github:sharkdp/bat\"
helper = { github = \"acme/helper\", bin = [{ wrap = { run = [{ tool = \"py\", path = \"bin/python\" }] } }] }

[env]
PY_ROOT = { tool = \"py\" }

[files]
\"~/.config/bat\" = { tool = \"bat\" }

[hooks.fmt]
run = \"hooks/fmt.sh\"
inputs = [{ tool = \"bat\" }]
";
    let mut hook_lines = BTreeMap::new();
    hook_lines.insert(
        RelPath::new("hooks/fmt.sh").unwrap(),
        b"#!/usr/bin/env python3".to_vec(),
    );
    let mut tool_cmds = BTreeMap::new();
    tool_cmds.insert(ToolName::new("py").unwrap(), vec!["python3".to_owned()]);

    let err_py = remove_tools(FileId(0), referenced, &["py"], &hook_lines, &tool_cmds).unwrap_err();
    assert_eq!(
        codes(&err_py),
        [Code::Command(CommandCode::ToolStillReferenced)]
    );
    // Referenced by [env], launcher, and hook shebang: 3 labels total.
    assert!(err_py.diagnostics()[0].labels.len() >= 3);

    let err_bat =
        remove_tools(FileId(0), referenced, &["bat"], &hook_lines, &tool_cmds).unwrap_err();
    assert_eq!(
        codes(&err_bat),
        [Code::Command(CommandCode::ToolStillReferenced)]
    );
    assert!(err_bat.diagnostics()[0].labels.len() >= 2);

    // E0706: inline table and dotted key forms.
    for uneditable in [
        "tools = { rg = \"github:BurntSushi/ripgrep\" }\n",
        "tools.rg = \"github:BurntSushi/ripgrep\"\n",
    ] {
        let err = add_tools(
            FileId(0),
            uneditable,
            None,
            &[spec("github:sharkdp/bat", None)],
        )
        .unwrap_err();
        assert_eq!(
            codes(&err),
            [Code::Command(CommandCode::UneditableTable)],
            "{uneditable}"
        );
    }
}
