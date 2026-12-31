//! Spec: docs/spec/manifest.md
//!
//! The short form `"KIND:LOCATION[@VERSION]"` and the table form of one tool
//! are the same tool.

mod support;

use gripsack_manifest::diag::{Code, DeclarationCode, FileCode, LockCode, Sources};
use gripsack_manifest::model::{Bin, LaunchArg, LaunchProgram, Source, Tool, ValueAtom};
use gripsack_manifest::names::ToolName;
use gripsack_manifest::spec::SpecDigest;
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
    let spec = support::digest(&manifest, "t");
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
    ("\"editable:vendor/a@b\"", "{ editable = \"vendor/a@b\" }"),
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
fn activate_in_forms_and_clashes() {
    let manifest = must_read(
        r#"
[environments.cpp]
activate_in = ["~/workspace/cpp", "/opt/cpp"]

[environments.leetcode]
activate_in = ["~/workspace/cpp/leetcode"]
"#,
    );
    let cpp = manifest
        .environments()
        .get(&gripsack_manifest::names::EnvName::new("cpp").unwrap())
        .unwrap();
    assert_eq!(cpp.activate_in.len(), 2);
    assert_eq!(cpp.activate_in[0].value.as_str(), "~/workspace/cpp");
    assert_eq!(cpp.activate_in[1].value.as_str(), "/opt/cpp");

    let read_err = |text: &str| {
        let mut sources = Sources::new();
        let file = sources.add("gripsack.toml", text);
        gripsack_manifest::read(file, text).unwrap_err()
    };
    assert_eq!(
        read_err("[environments.cpp]\nactivate_in = \"~/cpp\"\n").diagnostics()[0].code,
        Code::File(FileCode::WrongType)
    );
    assert_eq!(
        read_err("[environments.cpp]\nactivate_in = [\"relative/dir\"]\n").diagnostics()[0].code,
        Code::File(FileCode::InvalidPath)
    );
    assert_eq!(
        read_err(
            r#"
[environments.a]
activate_in = ["~/workspace/Cpp"]

[environments.b]
activate_in = ["~/workspace/cpp"]
"#
        )
        .diagnostics()[0]
            .code,
        Code::Declaration(DeclarationCode::DestinationClash)
    );
}

#[test]
fn project_prompt_name_is_parsed_and_validated() {
    let manifest = must_read("name = \"lc-cpp\"\n\n[tools]\n");
    assert_eq!(manifest.name().map(|n| n.value.as_str()), Some("lc-cpp"));

    let upper = must_read("name = \"MyApp_2.0+dev\"\n\n[tools]\n");
    assert_eq!(
        upper.name().map(|n| n.value.as_str()),
        Some("MyApp_2.0+dev")
    );

    let read_err = |text: &str| {
        let mut sources = Sources::new();
        let file = sources.add("gripsack.toml", text);
        gripsack_manifest::read(file, text).unwrap_err()
    };
    assert_eq!(
        read_err("name = 123\n").diagnostics()[0].code,
        Code::File(FileCode::WrongType)
    );
    for bad in ["", "a:b", "a/b", "-bad", "a b"] {
        assert_eq!(
            read_err(&format!("name = \"{bad}\"\n")).diagnostics()[0].code,
            Code::File(FileCode::InvalidName),
            "{bad:?}"
        );
    }
}

#[test]
fn a_git_ref_follows_the_last_at_sign_of_the_path() {
    let (with_user, _) = tool("", "\"git:ssh://git@git.corp.example/team/tool\"");
    assert_eq!(with_user.version, None);
    let (with_ref, _) = tool("", "\"git:ssh://git@git.corp.example/team/tool@main\"");
    assert_eq!(with_ref.version.unwrap().as_str(), "main");
    assert_eq!(with_ref.source, with_user.source);
}

// claim: MAN-15
#[test]
fn launcher_forms_and_refusals() {
    let read_err = |text: &str| {
        let mut sources = Sources::new();
        let file = sources.add("gripsack.toml", text);
        gripsack_manifest::read(file, text).unwrap_err()
    };

    // Every valid word form from RFC 2026-12-05-command-launchers.
    let manifest = must_read(
        r#"
[tools]
runtime = { path = "tools/runtime", bin = [] }
server = { path = "tools/server", bin = [
  "direct",
  { alias = "bin/direct" },
  { tsserver = { run = [{ tool = "runtime", path = "bin/node" }, { path = "lib/tsserver.js" }] } },
  { checker = { run = [{ tool = "runtime", path = "bin/node" }, "--flag", { path = "cli.mjs", prefix = "--entry=" }, { tool = "runtime", path = "share/data", prefix = "" }] } },
] }
python = { conda = "python", bin = [
  { py = { run = [{ path = "bin/python3" }, "-I", "-X", { home = ".cache/grip-py", prefix = "pycache_prefix=" }, { home = ".config/py" }] } },
] }
"#,
    );
    let server = manifest
        .tool(&ToolName::new("server").unwrap())
        .unwrap()
        .value
        .bin
        .as_ref()
        .unwrap();
    assert_eq!(server.len(), 4);
    let Bin::Launcher { name, run } = &server[3] else {
        panic!("expected launcher: {server:?}");
    };
    assert_eq!(name.as_str(), "checker");
    assert_eq!(
        run.program.tool.as_ref().map(|t| t.as_str()),
        Some("runtime")
    );
    assert_eq!(run.program.path.as_str(), "bin/node");
    assert_eq!(run.args.len(), 3);
    assert_eq!(
        run.args[0],
        LaunchArg {
            prefix: None,
            value: ValueAtom::Literal("--flag".to_owned())
        }
    );
    // Empty prefix canonicalizes to None.
    match &run.args[2] {
        LaunchArg {
            prefix,
            value: ValueAtom::Tool(LaunchProgram { tool, path }),
        } => {
            assert_eq!(tool.as_ref().map(|t| t.as_str()), Some("runtime"));
            assert_eq!(path.as_str(), "share/data");
            assert_eq!(*prefix, None);
        }
        other => panic!("expected Path arg, got {other:?}"),
    }

    let python = manifest
        .tool(&ToolName::new("python").unwrap())
        .unwrap()
        .value
        .bin
        .as_ref()
        .unwrap();
    let Bin::Launcher { run, .. } = &python[0] else {
        panic!("expected python launcher");
    };
    assert_eq!(run.program.tool, None);
    assert_eq!(run.program.path.as_str(), "bin/python3");
    match &run.args[2] {
        LaunchArg {
            prefix,
            value: ValueAtom::Home(path),
        } => {
            assert_eq!(path.as_str(), ".cache/grip-py");
            assert_eq!(prefix.as_deref(), Some("pycache_prefix="));
        }
        other => panic!("expected Home arg, got {other:?}"),
    }
    match &run.args[3] {
        LaunchArg {
            prefix,
            value: ValueAtom::Home(path),
        } => {
            assert_eq!(path.as_str(), ".config/py");
            assert_eq!(*prefix, None);
        }
        other => panic!("expected Home arg without prefix, got {other:?}"),
    }

    // Refusals: every malformed word, unknown key, mixed form, escaping path,
    // NUL byte, unbound tool (globally and per-environment), and duplicate name.
    let cases: &[(&str, Code)] = &[
        // Missing `run`
        (
            r#"[tools]
t = { path = "p", bin = [{ c = {} }] }"#,
            Code::File(FileCode::WrongType),
        ),
        // Unknown key beside `run`
        (
            r#"[tools]
t = { path = "p", bin = [{ c = { run = [{ path = "bin/p" }], extra = 1 } }] }"#,
            Code::File(FileCode::UnknownKey),
        ),
        // Empty `run`
        (
            r#"[tools]
t = { path = "p", bin = [{ c = { run = [] } }] }"#,
            Code::File(FileCode::WrongType),
        ),
        // Program as string (never shell snippet or PATH lookup)
        (
            r#"[tools]
t = { path = "p", bin = [{ c = { run = ["bin/p"] } }] }"#,
            Code::File(FileCode::WrongType),
        ),
        // Program missing `path`
        (
            r#"[tools]
t = { path = "p", bin = [{ c = { run = [{ tool = "t" }] } }] }"#,
            Code::File(FileCode::WrongType),
        ),
        // Program with unknown key (`home` or `prefix`)
        (
            r#"[tools]
t = { path = "p", bin = [{ c = { run = [{ home = "bin/p" }] } }] }"#,
            Code::File(FileCode::UnknownKey),
        ),
        (
            r#"[tools]
t = { path = "p", bin = [{ c = { run = [{ path = "bin/p", prefix = "x=" }] } }] }"#,
            Code::File(FileCode::UnknownKey),
        ),
        // Arg mixing `home` and `path` / `tool`
        (
            r#"[tools]
t = { path = "p", bin = [{ c = { run = [{ path = "bin/p" }, { home = "x", path = "y" }] } }] }"#,
            Code::File(FileCode::WrongType),
        ),
        (
            r#"[tools]
t = { path = "p", bin = [{ c = { run = [{ path = "bin/p" }, { home = "x", tool = "t" }] } }] }"#,
            Code::File(FileCode::WrongType),
        ),
        // Arg table with neither `path` nor `home`
        (
            r#"[tools]
t = { path = "p", bin = [{ c = { run = [{ path = "bin/p" }, { prefix = "x=" }] } }] }"#,
            Code::File(FileCode::WrongType),
        ),
        // Unknown key in arg
        (
            r#"[tools]
t = { path = "p", bin = [{ c = { run = [{ path = "bin/p" }, { path = "a", suffix = "z" }] } }] }"#,
            Code::File(FileCode::UnknownKey),
        ),
        // Absolute path or `..` in `path` or `home`
        (
            r#"[tools]
t = { path = "p", bin = [{ c = { run = [{ path = "/bin/sh" }] } }] }"#,
            Code::File(FileCode::InvalidPath),
        ),
        (
            r#"[tools]
t = { path = "p", bin = [{ c = { run = [{ path = "bin/p" }, { path = "../secret" }] } }] }"#,
            Code::File(FileCode::InvalidPath),
        ),
        (
            r#"[tools]
t = { path = "p", bin = [{ c = { run = [{ path = "bin/p" }, { home = "/etc/passwd" }] } }] }"#,
            Code::File(FileCode::InvalidPath),
        ),
        (
            r#"[tools]
t = { path = "p", bin = [{ c = { run = [{ path = "bin/p" }, { home = "../escape" }] } }] }"#,
            Code::File(FileCode::InvalidPath),
        ),
        // NUL byte in literal or prefix
        (
            "[tools]\nt = { path = \"p\", bin = [{ c = { run = [{ path = \"bin/p\" }, \"a\\u0000b\"] } }] }\n",
            Code::File(FileCode::InvalidPath),
        ),
        (
            "[tools]\nt = { path = \"p\", bin = [{ c = { run = [{ path = \"bin/p\" }, { home = \"x\", prefix = \"p\\u0000\" }] } }] }\n",
            Code::File(FileCode::InvalidPath),
        ),
        // Unbound tool globally
        (
            r#"[tools]
t = { path = "p", bin = [{ c = { run = [{ tool = "ghost", path = "bin/p" }] } }] }"#,
            Code::Declaration(DeclarationCode::UnknownTool),
        ),
        // Tool exists in another environment, NOT in `default` where `t` is exposed
        (
            r#"[tools]
t = { path = "p", bin = [{ c = { run = [{ tool = "rt", path = "bin/node" }] } }] }
[environments.extra.tools]
rt = "path:rt""#,
            Code::Declaration(DeclarationCode::UnknownTool),
        ),
        // Duplicate command name across direct export and launcher
        (
            r#"[tools]
t = { path = "p", bin = ["c", { c = { run = [{ path = "bin/p" }] } }] }"#,
            Code::Lock(LockCode::CommandClash),
        ),
        // Duplicate command name across two launchers
        (
            r#"[tools]
t = { path = "p", bin = [{ c = { run = [{ path = "bin/a" }] } }, { c = { run = [{ path = "bin/b" }] } }] }"#,
            Code::Lock(LockCode::CommandClash),
        ),
    ];
    for (input, expected) in cases {
        let report = read_err(input);
        assert!(
            report.diagnostics().iter().any(|d| d.code == *expected),
            "expected {expected:?} for:\n{input}\ngot: {report:?}"
        );
    }

    // Valid when declaring tool is only in the environment that has the referenced tool.
    must_read(
        r#"
[tools]
rt = { path = "rt", bin = [] }
[environments.dev.tools]
srv = { path = "srv", bin = [{ tsserver = { run = [{ tool = "rt", path = "bin/node" }, { path = "index.js" }] } }] }
"#,
    );
}

// claim: MAN-18
#[test]
fn tool_copy() {
    use gripsack_manifest::model::{FileRule, ToolMode};
    use gripsack_manifest::names::Destination;

    let manifest = must_read(
        r#"
[tools]
inter = { path = "fonts", bin = [] }

[files]
"~/.fonts/linked" = { tool = "inter", path = "otf" }
"~/.fonts/explicit-link" = { tool = "inter", path = "otf", as = "link" }
"~/.fonts/copied" = { tool = "inter", path = "otf", as = "copy", exclude = ["*.txt", "old/**"] }
"#,
    );
    let check = |dest: &str| {
        &manifest
            .files()
            .get(&Destination::new(dest).unwrap())
            .unwrap()
            .value
    };
    match check("~/.fonts/linked") {
        FileRule::Tool { mode, exclude, .. } => {
            assert_eq!(*mode, ToolMode::Link);
            assert!(exclude.is_empty());
        }
        other => panic!("unexpected {other:?}"),
    }
    match check("~/.fonts/explicit-link") {
        FileRule::Tool { mode, exclude, .. } => {
            assert_eq!(*mode, ToolMode::Link);
            assert!(exclude.is_empty());
        }
        other => panic!("unexpected {other:?}"),
    }
    match check("~/.fonts/copied") {
        FileRule::Tool { mode, exclude, .. } => {
            assert_eq!(*mode, ToolMode::Copy);
            assert_eq!(exclude.len(), 2);
        }
        other => panic!("unexpected {other:?}"),
    }

    // `as = "block"`, other strings, non-strings -> E0103; `exclude` without `as = "copy"` -> E0102.
    let cases: &[(&str, Code)] = &[
        (
            "[tools]\nt = \"path:p\"\n[files]\n\"~/.x\" = { tool = \"t\", as = \"block\" }\n",
            Code::File(FileCode::WrongType),
        ),
        (
            "[tools]\nt = \"path:p\"\n[files]\n\"~/.x\" = { tool = \"t\", as = \"symlink\" }\n",
            Code::File(FileCode::WrongType),
        ),
        (
            "[tools]\nt = \"path:p\"\n[files]\n\"~/.x\" = { tool = \"t\", as = true }\n",
            Code::File(FileCode::WrongType),
        ),
        (
            "[tools]\nt = \"path:p\"\n[files]\n\"~/.x\" = { tool = \"t\", exclude = [\"*.txt\"] }\n",
            Code::File(FileCode::UnknownKey),
        ),
        (
            "[tools]\nt = \"path:p\"\n[files]\n\"~/.x\" = { tool = \"t\", as = \"link\", exclude = [\"*.txt\"] }\n",
            Code::File(FileCode::UnknownKey),
        ),
    ];
    let read_err = |text: &str| {
        let mut sources = gripsack_manifest::diag::Sources::new();
        let file = sources.add("gripsack.toml", text);
        gripsack_manifest::read(file, text).expect_err("expected refusal")
    };
    for (input, expected) in cases {
        let report = read_err(input);
        assert!(
            report.diagnostics().iter().any(|d| d.code == *expected),
            "expected {expected:?} for:\n{input}\ngot: {report:?}"
        );
    }
}

// claim: MAN-19
#[test]
fn env_tool_values() {
    use gripsack_manifest::model::{EnvAtom, EnvExpr, ToolEntry};
    use gripsack_manifest::names::VarName;

    let manifest = must_read(
        r#"
[tools]
jdk = { path = "jdk", bin = [] }
fmt = { path = "fmt", bin = [] }

[env]
JAVA_HOME = { tool = "jdk" }
JDK_LIB = { tool = "jdk", path = "lib/python3.*" }
CMAKE_PREFIX_PATH = [{ tool = "fmt" }, "~/local", "/opt/extra"]

[environments.cpp.tools]
asio = { path = "asio", bin = [] }

[environments.cpp.env]
ASIO_INC = { tool = "asio", path = "include" }
PREFIXES = [{ tool = "fmt" }, { tool = "asio" }]
"#,
    );
    let get = |name: &str| {
        &manifest
            .env()
            .get(&VarName::new(name).unwrap())
            .unwrap()
            .value
    };
    assert!(matches!(
        get("JAVA_HOME"),
        EnvExpr::Value(EnvAtom::Value(ValueAtom::Tool(ToolEntry { tool, path: None }))) if tool.value.as_str() == "jdk"
    ));
    assert!(matches!(
        get("JDK_LIB"),
        EnvExpr::Value(EnvAtom::Value(ValueAtom::Tool(ToolEntry { tool, path: Some(p) }))) if tool.value.as_str() == "jdk" && p.as_str() == "lib/python3.*"
    ));
    match get("CMAKE_PREFIX_PATH") {
        EnvExpr::List(parts) => {
            assert_eq!(parts.len(), 3);
            assert!(
                matches!(&parts[0], EnvAtom::Value(ValueAtom::Tool(ToolEntry { tool, .. })) if tool.value.as_str() == "fmt")
            );
            assert_eq!(
                parts[1],
                EnvAtom::Value(ValueAtom::Home("local".to_owned()))
            );
            assert_eq!(
                parts[2],
                EnvAtom::Value(ValueAtom::Literal("/opt/extra".to_owned()))
            );
        }
        other => panic!("expected list, got {other:?}"),
    }

    let read_err = |text: &str| {
        let mut sources = gripsack_manifest::diag::Sources::new();
        let file = sources.add("gripsack.toml", text);
        gripsack_manifest::read(file, text).expect_err("expected refusal")
    };
    let cases: &[(&str, Code)] = &[
        // Unknown tool in single ref
        (
            "[env]\nJAVA_HOME = { tool = \"ghost\" }\n",
            Code::Declaration(DeclarationCode::UnknownTool),
        ),
        // Unknown tool in list
        (
            "[tools]\nfmt = \"path:fmt\"\n[env]\nP = [{ tool = \"fmt\" }, { tool = \"ghost\" }]\n",
            Code::Declaration(DeclarationCode::UnknownTool),
        ),
        // Tool exists in another environment, not reachable from default
        (
            "[env]\nA = { tool = \"asio\" }\n[environments.cpp.tools]\nasio = \"path:asio\"\n",
            Code::Declaration(DeclarationCode::UnknownTool),
        ),
        // Empty list refused
        ("[env]\nP = []\n", Code::File(FileCode::WrongType)),
        // Table without `tool`
        (
            "[env]\nP = { path = \"lib\" }\n",
            Code::File(FileCode::WrongType),
        ),
        // Unknown key inside `{ tool }`
        (
            "[tools]\nfmt = \"path:fmt\"\n[env]\nP = { tool = \"fmt\", extra = 1 }\n",
            Code::File(FileCode::UnknownKey),
        ),
        // `PATH` is never replaced, in table and list forms too
        (
            "[tools]\nfmt = \"path:fmt\"\n[env]\nPATH = { tool = \"fmt\" }\n",
            Code::Declaration(DeclarationCode::PathInEnv),
        ),
        (
            "[tools]\nfmt = \"path:fmt\"\n[env]\nPATH = [{ tool = \"fmt\" }]\n",
            Code::Declaration(DeclarationCode::PathInEnv),
        ),
    ];
    for (input, expected) in cases {
        let report = read_err(input);
        assert!(
            report.diagnostics().iter().any(|d| d.code == *expected),
            "expected {expected:?} for:\n{input}\ngot: {report:?}"
        );
    }
}

/// Every form a variable has, and that an environment and a hook read them
/// alike.
// claim: MAN-20
#[test]
fn one_grammar_of_values() {
    use gripsack_manifest::model::{EnvAtom, EnvExpr, ToolEntry};
    use gripsack_manifest::names::{HookName, VarName};

    let text = |text: &str| EnvAtom::Value(ValueAtom::Literal(text.to_owned()));
    let home = |rest: &str| EnvAtom::Value(ValueAtom::Home(rest.to_owned()));
    let cases: Vec<(&str, EnvExpr)> = vec![
        ("\"x:y\"", EnvExpr::Value(text("x:y"))),
        ("\"~/x\"", EnvExpr::Value(home("x"))),
        ("{ home = \"x\" }", EnvExpr::Value(home("x"))),
        ("{ set = \"x\" }", EnvExpr::Value(text("x"))),
        (
            "{ set = [\"x\", \"~/y\"] }",
            EnvExpr::List(vec![text("x"), home("y")]),
        ),
        ("{ caller = true }", EnvExpr::Value(EnvAtom::Caller)),
        (
            "[\"x\", { caller = true }]",
            EnvExpr::List(vec![text("x"), EnvAtom::Caller]),
        ),
        (
            "{ prepend = [\"~/a\"], append = [\"b\", { home = \"c\" }] }",
            EnvExpr::Extend {
                prepend: vec![home("a")],
                append: vec![text("b"), home("c")],
            },
        ),
        (
            "{ append = [\"b\"] }",
            EnvExpr::Extend {
                prepend: Vec::new(),
                append: vec![text("b")],
            },
        ),
        ("{ unset = true }", EnvExpr::Unset),
    ];
    let name = VarName::new("A").unwrap();
    let hook = HookName::new("h").unwrap();
    for (value, expected) in &cases {
        let m = must_read(&format!(
            "[env]\nA = {value}\n[hooks]\nh = {{ run = \"h.sh\", env = {{ A = {value} }} }}\n"
        ));
        assert_eq!(m.env().get(&name).unwrap().value, *expected, "{value}");
        let own = &m.hooks().get(&hook).unwrap().value.env;
        assert_eq!(own.get(&name).unwrap().value, *expected, "{value}");
    }

    // A tool is one in every place, and unknown in every place.
    let m = must_read(
        "[tools]\nt = \"path:t\"\n[env]\nA = { prepend = [{ tool = \"t\", path = \"man\" }] }\n",
    );
    let tools: Vec<&ToolEntry> = m.env().get(&name).unwrap().value.tools().collect();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].path.as_ref().unwrap().as_str(), "man");

    let wrong = Code::File(FileCode::WrongType);
    for (value, code) in [
        ("{ prepend = [] }", wrong),
        ("{ prepend = \"x\" }", wrong),
        ("{ prepend = [{ caller = true }] }", wrong),
        ("[{ caller = true }, \"x\", { caller = true }]", wrong),
        ("{ unset = false }", wrong),
        ("{ caller = false }", wrong),
        ("{ set = { set = \"x\" } }", wrong),
        ("{ tool = \"t\", home = \"x\" }", wrong),
        ("{ dest = \"~/x\" }", wrong),
        ("{}", wrong),
        (
            "{ prepend = [\"x\"], set = \"y\" }",
            Code::File(FileCode::UnknownKey),
        ),
        (
            "{ unset = true, append = [\"x\"] }",
            Code::File(FileCode::UnknownKey),
        ),
        ("{ home = \"/x\" }", Code::File(FileCode::InvalidPath)),
        (
            "{ append = [{ tool = \"ghost\" }] }",
            Code::Declaration(DeclarationCode::UnknownTool),
        ),
    ] {
        let text = format!("[tools]\nt = \"path:t\"\n[env]\nA = {value}\n");
        let mut sources = gripsack_manifest::diag::Sources::new();
        let file = sources.add("gripsack.toml", &text);
        let report = gripsack_manifest::read(file, &text).expect_err(value);
        assert!(
            report.diagnostics().iter().any(|d| d.code == code),
            "{value}: {report:?}"
        );
    }
}
