//! Spec: docs/spec/manifest.md
//!
//! `home_plan`: the destinations and hooks of an environment from the file,
//! the lock and a listing, with no filesystem. The interpreter of a hook
//! (`HOOK-1`), the single-layer rule, a tree expanded to its files, and the
//! refusals `E0125`, `E0126`, `E0128` and `E0129`.

mod support;

use gripsack_manifest::diag::{Code, DeclarationCode, FileCode, Sources};
use gripsack_manifest::document::Format;
use gripsack_manifest::home::{
    Content, HomePlan, Interpreter, Leaf, Mode, ToolPath, WorkspaceListing, home_plan, matches,
    wanted,
};
use gripsack_manifest::lock::{self, Lock};
use gripsack_manifest::model::{Manifest, PatchKeys};
use gripsack_manifest::names::{EnvName, Glob, RelPath, ToolName};
use support::must_read;

const FILE: Leaf = Leaf::File { executable: false };

fn block(m: &Manifest, name: &str, digit: char, bin: &str) -> String {
    let spec = support::digest(m, name);
    let tree: String = std::iter::repeat_n(digit, 64).collect();
    format!(
        r#"
[[pin]]
name = "{name}"
source = "url:https://example.org/dist/{name}"
spec = "{spec}"

[pin.linux-x86_64]
inferred = ["strip", "bin", "abi"]
trust_grade = "mirror_tofu"
url = "https://example.org/dist/{name}"
sha256 = "c84d384f2a25cca2a8fde5eb61b0f81f728e5f778a232211b176ea80143877bc"
tree = "{tree}"
strip = 0
bin = {bin}
"#
    )
}

fn lock_of(blocks: &[String]) -> Lock {
    let text = format!("version = 2\n{}", blocks.concat());
    let mut sources = Sources::new();
    lock::read(sources.add("gripsack.lock", text.as_str()), &text)
        .unwrap_or_else(|report| panic!("{text}\n{}", support::render(&text, &report)))
}

fn listing(leaves: &[&str]) -> WorkspaceListing {
    let mut listing = WorkspaceListing::new();
    for path in leaves {
        listing.leaf(*path, FILE);
    }
    listing
}

fn planned(text: &str, lock: &Lock, env: Option<&str>, listing: &WorkspaceListing) -> HomePlan {
    let m = must_read(text);
    let env = env.map(|name| EnvName::new(name).unwrap());
    home_plan(&m, lock, env.as_ref(), listing).unwrap_or_else(|report| {
        panic!("{text}\ndoes not plan:\n{}", support::render(text, &report))
    })
}

fn refused(text: &str, lock: &Lock, listing: &WorkspaceListing) -> Vec<Code> {
    let m = must_read(text);
    match home_plan(&m, lock, None, listing) {
        Ok(plan) => panic!("{text}\nplans: {plan:#?}"),
        Err(report) => report.diagnostics().iter().map(|d| d.code).collect(),
    }
}

fn rows(plan: &HomePlan) -> Vec<(String, Mode, String)> {
    plan.destinations
        .iter()
        .map(|d| {
            let from = match &d.content {
                Content::Absent => "absent".to_owned(),
                Content::Patch { .. } => "keys".to_owned(),
                Content::File { path, .. } => path.to_string(),
                Content::WholeTree { path, .. } => format!("whole:{path}"),
                Content::Tool { tool, path, .. } => match path {
                    ToolPath::Root => format!("tool:{tool}"),
                    ToolPath::Path(path) => format!("tool:{tool}/{path}"),
                    ToolPath::Glob(glob) => format!("tool:{tool}/{glob}"),
                },
                Content::External { target } => format!("symlink:{target}"),
                Content::Launcher { owner, command, .. } => format!("launcher:{owner}:{command}"),
            };
            (d.destination.to_string(), d.mode, from)
        })
        .collect()
}

const HOOKS: &str = r#"
[tools]
python = { url = "https://example.org/dist/python", bin = ["python3"] }
jq = "url:https://example.org/dist/jq"

[hooks]
fonts = "hooks/fonts.sh"
"#;

fn hook_lock() -> Lock {
    let m = must_read(HOOKS);
    lock_of(&[
        block(&m, "jq", 'b', r#"{ jq = "jq" }"#),
        block(&m, "python", 'a', r#"{ python3 = "bin/python3" }"#),
    ])
}

/// The plan's interpreter for a script whose first line is `line`, or the
/// code that refuses it.
fn interpreter(line: &[u8]) -> Result<Interpreter, Code> {
    let m = must_read(HOOKS);
    let mut listing = WorkspaceListing::new();
    listing.script(&RelPath::new("hooks/fonts.sh").unwrap(), line);
    match home_plan(&m, &hook_lock(), None, &listing) {
        Ok(plan) => Ok(plan.hooks[0].interpreter.clone()),
        Err(report) => {
            let codes: Vec<Code> = report.diagnostics().iter().map(|d| d.code).collect();
            assert_eq!(codes.len(), 1, "{report:#?}");
            Err(codes[0])
        }
    }
}

fn machine(program: &str, argument: Option<&str>) -> Result<Interpreter, Code> {
    Ok(Interpreter::Machine {
        program: program.to_owned(),
        argument: argument.map(str::to_owned),
    })
}

fn environment(tool: &str, path: &str) -> Result<Interpreter, Code> {
    Ok(Interpreter::Environment {
        tool: ToolName::new(tool).unwrap(),
        path: RelPath::new(path).unwrap(),
    })
}

// claim: HOOK-1
#[test]
fn hook_interpreters() {
    let refused = Err(Code::Declaration(DeclarationCode::HookInterpreter));
    let long = [b"#!/bin/sh ".as_slice(), &[b'x'; 246]].concat();
    assert_eq!(long.len(), 256);
    let longest = [b"#!/bin/sh ".as_slice(), &[b'x'; 245]].concat();
    let table: Vec<(&[u8], Result<Interpreter, Code>)> = vec![
        // No `#!`: the machine's shell.
        (b"echo fonts", machine("/bin/sh", None)),
        (b"", machine("/bin/sh", None)),
        (b"# a comment", machine("/bin/sh", None)),
        // `env NAME`: the environment's command, else the tool's `bin/NAME`.
        (
            b"#!/usr/bin/env python3",
            environment("python", "bin/python3"),
        ),
        (b"#!/bin/env python3", environment("python", "bin/python3")),
        (b"#! /usr/bin/env  jq ", environment("jq", "jq")),
        (
            b"#!/usr/bin/env python",
            environment("python", "bin/python"),
        ),
        // Neither: the machine's `PATH` is never searched.
        (b"#!/usr/bin/env bash", refused.clone()),
        (b"#!/usr/bin/env sh", refused.clone()),
        // An absolute path is the machine's, with the rest as one argument.
        (b"#!/bin/sh", machine("/bin/sh", None)),
        (b"#!/bin/bash", machine("/bin/bash", None)),
        (b"#! /bin/bash -eu", machine("/bin/bash", Some("-eu"))),
        (b"#!/bin/bash -e -u", machine("/bin/bash", Some("-e -u"))),
        (b"#!/usr/bin/python3", machine("/usr/bin/python3", None)),
        (b"#!/usr/bin/envy x", machine("/usr/bin/envy", Some("x"))),
        (&longest, machine("/bin/sh", Some(&"x".repeat(245)))),
        // Anything else.
        (b"#!bash", refused.clone()),
        (b"#!bin/sh", refused.clone()),
        (b"#!", refused.clone()),
        (b"#!   ", refused.clone()),
        (b"#!/usr/bin/env", refused.clone()),
        (b"#!/usr/bin/env -S python3 -u", refused.clone()),
        (b"#!/usr/bin/env python3 -u", refused.clone()),
        (b"#!/bin/sh\r", refused.clone()),
        (b"#!/bin/sh\t-e", refused.clone()),
        (b"#!/bin/\x1bsh", refused.clone()),
        (b"#!/bin/\xffsh", refused.clone()),
        (&long, refused.clone()),
    ];
    for (line, expected) in table {
        assert_eq!(
            interpreter(line),
            expected,
            "{:?}",
            String::from_utf8_lossy(line)
        );
    }
}

#[test]
fn a_hook_without_its_script_is_refused() {
    assert_eq!(
        refused(HOOKS, &hook_lock(), &WorkspaceListing::new()),
        [Code::Declaration(DeclarationCode::HookInterpreter)]
    );
}

#[test]
fn a_hook_names_the_tools_of_its_variables_and_its_interpreter() {
    let text = r#"
[tools]
jq = "url:https://example.org/dist/jq"

[environments.fonts.tools]
python = { url = "https://example.org/dist/python", bin = ["python3"] }

[hooks.fonts]
run = "hooks/fonts.py"
env = { FONTS = "~/.fonts", JQ = { tool = "jq", path = "share/*.json" }, PY = { tool = "python" } }
"#;
    let m = must_read(text);
    let lock = lock_of(&[
        block(&m, "jq", 'b', r#"{ jq = "jq" }"#),
        block(&m, "python", 'a', r#"{ python3 = "bin/python3" }"#),
    ]);
    let mut listing = WorkspaceListing::new();
    listing.script(&RelPath::new("hooks/fonts.py").unwrap(), "#!/bin/sh");
    let plan = home_plan(&m, &lock, None, &listing).unwrap();
    // `python` is of another environment: the hook names it, so the plan
    // has it, and the default's commands do not.
    let tools: Vec<&str> = plan.tools.iter().map(|tool| tool.name.as_str()).collect();
    assert_eq!(tools, ["jq", "python"]);
    assert_eq!(
        rows(&plan),
        [(
            "~/.local/bin/jq".to_owned(),
            Mode::Link,
            "tool:jq/jq".to_owned()
        )]
    );
    assert!(plan.destinations[0].command);
    let names: Vec<&str> = plan.hooks[0]
        .env
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(names, ["FONTS", "JQ", "PY"]);
    assert_eq!(
        wanted(&m).scripts,
        [RelPath::new("hooks/fonts.py").unwrap()]
    );
}

/// A command directory moves the commands, which stay commands; one that
/// names `~/.local/bin` is the default (#610).
// claim: MAN-13
#[test]
fn bin_directory_moves_the_commands() {
    let text = r#"
[tools]
jq = "url:https://example.org/dist/jq"

[environments.remote]
bin = "/usr/local/bin"

[environments.local]
bin = "~/.local/bin"
"#;
    let m = must_read(text);
    let lock = lock_of(&[block(&m, "jq", 'b', r#"{ jq = "jq" }"#)]);
    let listing = WorkspaceListing::new();
    let remote = EnvName::new("remote").unwrap();
    let plan = home_plan(&m, &lock, Some(&remote), &listing).unwrap();
    assert_eq!(
        rows(&plan),
        [(
            "/usr/local/bin/jq".to_owned(),
            Mode::Link,
            "tool:jq/jq".to_owned()
        )]
    );
    assert!(plan.destinations[0].command);
    assert_eq!(
        plan.bin.as_ref().map(|d| d.as_str()),
        Some("/usr/local/bin")
    );
    for env in [None, Some(EnvName::new("local").unwrap())] {
        let plan = home_plan(&m, &lock, env.as_ref(), &listing).unwrap();
        assert_eq!(rows(&plan)[0].0, "~/.local/bin/jq");
        assert_eq!(plan.bin, None);
    }
}

const RULES: &str = r#"
[home]
exclude = ["README.md", "**/*.bak", ".cache"]

[files]
"~/.bashrc" = "block"
"~/.config/git/config" = "copy"
"~/.config/nvim" = { link = "nvim", exclude = ["**/*.swp"] }
"/etc/motd" = { copy = "etc/motd" }
"#;

#[test]
fn the_single_layer_rule() {
    let mut listing = listing(&[
        "home/.bashrc",
        "home/.config/git/config",
        "home/.profile",
        "home/README.md",
        "home/.config/x.bak",
        "home/.cache/deep/file",
        "nvim/init.lua",
        "nvim/lua/a.lua",
        "nvim/lua/.a.lua.swp",
        "etc/motd",
        "elsewhere/ignored",
    ]);
    listing.leaf("home/bin/tool", Leaf::File { executable: true });
    listing.leaf("home/.link", Leaf::Link);
    let plan = planned(RULES, &lock_of(&[]), None, &listing);
    let row = |d: &str, mode, from: &str| (d.to_owned(), mode, from.to_owned());
    assert_eq!(
        rows(&plan),
        [
            row("/etc/motd", Mode::Copy, "etc/motd"),
            row("~/.bashrc", Mode::Block, "home/.bashrc"),
            row(
                "~/.config/git/config",
                Mode::Copy,
                "home/.config/git/config"
            ),
            row("~/.config/nvim/init.lua", Mode::Link, "nvim/init.lua"),
            row("~/.config/nvim/lua/a.lua", Mode::Link, "nvim/lua/a.lua"),
            row("~/.link", Mode::Link, "home/.link"),
            row("~/.profile", Mode::Link, "home/.profile"),
            row("~/bin/tool", Mode::Link, "home/bin/tool"),
        ]
    );
    let leaf = |d: &str| {
        plan.destinations
            .iter()
            .find(|p| p.destination.as_str() == d)
            .map(|p| match &p.content {
                Content::File { leaf, .. } => *leaf,
                Content::Absent
                | Content::Patch { .. }
                | Content::WholeTree { .. }
                | Content::Tool { .. }
                | Content::External { .. }
                | Content::Launcher { .. } => {
                    panic!("{d} is not a file")
                }
            })
            .unwrap()
    };
    assert_eq!(leaf("~/bin/tool"), Leaf::File { executable: true });
    assert_eq!(leaf("~/.link"), Leaf::Link);
    assert!(plan.warnings.is_empty());
    let m = must_read(RULES);
    assert_eq!(
        wanted(&m).trees,
        [
            RelPath::new("etc/motd").unwrap(),
            RelPath::new("nvim").unwrap()
        ]
    );
}

#[test]
fn an_entry_without_a_source_is_refused() {
    let lock = lock_of(&[]);
    // No file under `home/` for a bare mode.
    assert_eq!(
        refused("[files]\n\"~/.bashrc\" = \"block\"\n", &lock, &listing(&[])),
        [Code::Declaration(DeclarationCode::FilesSource)]
    );
    // A source the workspace does not have.
    assert_eq!(
        refused(
            "[files]\n\"~/.x\" = { copy = \"missing\" }\n",
            &lock,
            &listing(&["home/.y"])
        ),
        [Code::Declaration(DeclarationCode::FilesSource)]
    );
    // A block comes from one file.
    assert_eq!(
        refused(
            "[files]\n\"~/.x\" = { block = \"tree\" }\n",
            &lock,
            &listing(&["tree/a"])
        ),
        [Code::Declaration(DeclarationCode::FilesSource)]
    );
}

#[test]
fn a_hidden_home_file_is_refused() {
    assert_eq!(
        refused(
            "[files]\n\"~/.x\" = { copy = \"other/x\" }\n",
            &lock_of(&[]),
            &listing(&["home/.x", "other/x"])
        ),
        [Code::Declaration(DeclarationCode::HiddenHomeFile)]
    );
}

#[test]
fn clashing_destinations_are_refused() {
    let lock = lock_of(&[]);
    // A tree and an entry of the same table give one destination.
    assert_eq!(
        refused(
            "[files]\n\"~/.d\" = { link = \"tree\" }\n\"~/.d/a\" = { copy = \"other\" }\n",
            &lock,
            &listing(&["tree/a", "other"])
        ),
        [Code::Declaration(DeclarationCode::DestinationClash)]
    );
    // A destination inside another.
    assert_eq!(
        refused(
            "[files]\n\"~/.d\" = { link = \"file\" }\n",
            &lock,
            &listing(&["file", "home/.d/inner"])
        ),
        [Code::Declaration(DeclarationCode::DestinationClash)]
    );
    // Two that differ only in case.
    assert_eq!(
        refused("", &lock, &listing(&["home/.Config", "home/.config"])),
        [Code::Declaration(DeclarationCode::DestinationClash)]
    );
    // A name that is not UTF-8 is never converted.
    let mut odd = WorkspaceListing::new();
    odd.leaf(b"home/\xff".to_vec(), FILE);
    assert_eq!(
        refused("", &lock, &odd),
        [Code::File(FileCode::InvalidPath)]
    );
}

#[test]
fn a_command_and_an_entry_at_one_destination_clash() {
    let text = r#"
[tools]
jq = "url:https://example.org/dist/jq"
"#;
    let m = must_read(text);
    let lock = lock_of(&[block(&m, "jq", 'b', r#"{ jq = "jq" }"#)]);
    assert_eq!(
        refused(text, &lock, &listing(&["home/.local/bin/jq"])),
        [Code::Declaration(DeclarationCode::DestinationClash)]
    );
}

#[test]
fn an_unmatched_home_directory_is_a_warning() {
    let mut listing = listing(&["home/.a", "home.work/.b", "home.typo/.c"]);
    listing.home_dir("home.work");
    listing.home_dir("home.typo");
    let plan = planned("[environments.work]\n", &lock_of(&[]), None, &listing);
    let codes: Vec<Code> = plan.warnings.iter().map(|w| w.code).collect();
    assert_eq!(
        codes,
        [Code::Declaration(DeclarationCode::UnmatchedHomeDirectory)]
    );
    assert!(plan.warnings[0].message.contains("home.typo/"));
    // A layer that is not applied contributes nothing.
    assert_eq!(rows(&plan).len(), 1);
}

#[test]
fn path_globs() {
    let glob = |text: &str| Glob::path(text).unwrap();
    for (pattern, path, expected) in [
        ("*.md", "README.md", true),
        ("*.md", "docs/README.md", false),
        ("**/*.md", "docs/README.md", true),
        ("**/*.md", "README.md", true),
        ("**/*.md", "a/b/c.md", true),
        ("docs/**", "docs/a/b", true),
        ("docs/**", "docs", true),
        ("docs/*", "docs/a/b", false),
        ("a/**/z", "a/z", true),
        ("a/**/z", "a/b/c/z", true),
        ("a/**/z", "a/b/c", false),
        ("?.txt", "a.txt", true),
        ("?.txt", "ab.txt", false),
    ] {
        assert_eq!(
            matches(&glob(pattern), path),
            expected,
            "{pattern} on {path}"
        );
    }
}

/// `{ symlink = "/PATH" }` (#613): a normalized path from `/` or `~/`, kept
/// as written; every other spelling is `E0106`, and it takes no other key.
// claim: MAN-11
#[test]
fn an_external_link_names_one_path() {
    let m = must_read(
        "[files]\n\"~/.local/bin/clangd\" = { symlink = \"/opt/corp/bin/clangd\" }\n\"/etc/x\" = { symlink = \"/srv/other checkout/run.sh\" }\n\"~/z\" = { symlink = \"~/src/z/run\" }\n",
    );
    let lock = {
        let text = "version = 2\n";
        let mut sources = Sources::new();
        lock::read(sources.add("gripsack.lock", text), text).unwrap()
    };
    let plan = home_plan(&m, &lock, None, &WorkspaceListing::new()).unwrap();
    assert_eq!(
        rows(&plan),
        vec![
            (
                "/etc/x".to_owned(),
                Mode::Link,
                "symlink:/srv/other checkout/run.sh".to_owned()
            ),
            (
                "~/.local/bin/clangd".to_owned(),
                Mode::Link,
                "symlink:/opt/corp/bin/clangd".to_owned()
            ),
            (
                "~/z".to_owned(),
                Mode::Link,
                "symlink:~/src/z/run".to_owned()
            ),
        ]
    );
    // Not in what the engine lists: the target is never read.
    assert!(gripsack_manifest::home::wanted(&m).trees.is_empty());
    for target in [
        "relative/path",
        "~",
        "~/",
        "~/bin/",
        "~/a/../b",
        "~/a~",
        "~user/bin/tool",
        "/opt/~/tool",
        "/opt/$VERSION/tool",
        "/opt/*/tool",
        "/opt/tool?",
        "/opt/[ab]/tool",
        "/opt/./tool",
        "/opt/../tool",
        "/opt//tool",
        "/opt/tool/",
        "/",
        "",
    ] {
        let text = format!("[files]\n\"~/t\" = {{ symlink = \"{target}\" }}\n");
        support::refused(
            &text,
            Code::File(FileCode::InvalidPath),
            &format!("\"{target}\""),
        );
    }
    support::refused(
        "[files]\n\"~/t\" = { symlink = \"/opt/t\", link = \"x\" }\n",
        Code::File(FileCode::WrongType),
        "link",
    );
    support::refused(
        "[files]\n\"~/t\" = { symlink = \"/opt/t\", exclude = [\"x\"] }\n",
        Code::File(FileCode::UnknownKey),
        "exclude",
    );
}

// claim: MAN-14
#[test]
fn hook_inputs_and_schedule() {
    use gripsack_manifest::home::ResolvedHookInput;
    use gripsack_manifest::model::{EnvAtom, EnvExpr, ValueAtom};
    use gripsack_manifest::names::{Destination, HookName, VarName};

    let text = r#"
[tools]
jq = "url:https://example.org/dist/jq"

[environments.extra.tools]
bat = "url:https://example.org/dist/bat"

[env]
EDITOR = "hx"

[environments.work.env]
WORK_ONLY = "yes"

[files]
"~/.config/app/base.json" = { copy = "configs/base.json" }

[hooks]
verify = {
  run = "hooks/verify.sh",
  inputs = [{ hook = "merge" }, { hook = "editor" }],
}
merge = {
  run = "hooks/merge.sh",
  env = { BASE = { dest = "~/.config/app/base.json" } },
  inputs = ["~/.config/app/**", "inputs/*.json"],
}
editor = {
  run = "hooks/editor.sh",
  inputs = [{ env = "EDITOR" }, { env = "WORK_ONLY" }, { tool = "bat", path = "share/**" }],
}
"#;
    let m = must_read(text);
    // `wanted` collects workspace globs across all hooks.
    assert_eq!(
        wanted(&m).hook_globs,
        [Glob::path("inputs/*.json").unwrap()]
    );

    let lock = lock_of(&[
        block(&m, "jq", 'a', r#"{ jq = "jq" }"#),
        block(&m, "bat", 'b', r#"{ bat = "bat" }"#),
    ]);
    let mut listing = listing(&["configs/base.json", "home/.config/app/extra.json"]);
    for script in ["hooks/verify.sh", "hooks/merge.sh", "hooks/editor.sh"] {
        listing.script(&RelPath::new(script).unwrap(), "#!/bin/sh");
    }

    let plan = home_plan(&m, &lock, None, &listing).unwrap();
    // Scheduled topological order with lexicographic tie-breaking: editor, merge, verify.
    let order: Vec<&str> = plan.hooks.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(order, ["editor", "merge", "verify"]);

    // `{ tool = "bat" }` in hook.inputs brings `bat` into `HomePlan.tools` even from another env.
    let tool_names: Vec<&str> = plan.tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(tool_names, ["bat", "jq"]);

    // `editor`: EDITOR is bound, WORK_ONLY is unset in `default`.
    let editor = &plan.hooks[0];
    assert!(editor.inputs.contains(&ResolvedHookInput::Variable {
        name: VarName::new("EDITOR").unwrap(),
        value: Some(EnvExpr::Value(EnvAtom::Value(ValueAtom::Literal(
            "hx".to_owned()
        )))),
    }));
    assert!(editor.inputs.contains(&ResolvedHookInput::Variable {
        name: VarName::new("WORK_ONLY").unwrap(),
        value: None,
    }));

    // `merge`: overlay destinations matched via `kernel::inputs::select_paths`.
    let merge = &plan.hooks[1];
    assert_eq!(
        merge.env,
        vec![(VarName::new("BASE").unwrap(), merge.env[0].1.clone())]
    );
    let base = Destination::new("~/.config/app/base.json").unwrap();
    assert!(matches!(
        &merge.env[0].1,
        EnvExpr::Value(EnvAtom::Destination(dest)) if dest.value == base
    ));
    assert!(merge.inputs.contains(&ResolvedHookInput::Destination(
        Destination::new("~/.config/app/base.json").unwrap()
    )));
    let base = Destination::new("~/.config/app/base.json").unwrap();
    assert!(matches!(
        &merge.env[0].1,
        EnvExpr::Value(EnvAtom::Destination(dest)) if dest.value == base
    ));
    assert!(merge.inputs.contains(&ResolvedHookInput::Destination(
        Destination::new("~/.config/app/extra.json").unwrap()
    )));
    assert!(merge.inputs.contains(&ResolvedHookInput::Workspace(
        Glob::path("inputs/*.json").unwrap()
    )));

    // `verify`: direct predecessors ascending.
    assert_eq!(
        plan.hooks[2].predecessors,
        vec![
            HookName::new("editor").unwrap(),
            HookName::new("merge").unwrap()
        ]
    );

    // Unbound `{ dest }` in `hook.env` -> E0132.
    let mut bad_dest_listing = WorkspaceListing::new();
    bad_dest_listing.script(&RelPath::new("hooks/h.sh").unwrap(), "#!/bin/sh");
    assert_eq!(
        refused(
            "[hooks]\nh = { run = \"hooks/h.sh\", env = { X = { dest = \"~/.missing\" } } }\n",
            &lock_of(&[]),
            &bad_dest_listing
        ),
        [Code::Declaration(DeclarationCode::UnboundHookInput)]
    );

    // Unbound `{ hook }` in active environment -> E0132.
    assert_eq!(
        refused(
            "[hooks]\nh = { run = \"hooks/h.sh\", inputs = [{ hook = \"missing\" }] }\n",
            &lock_of(&[]),
            &bad_dest_listing
        ),
        [Code::Declaration(DeclarationCode::UnboundHookInput)]
    );

    // Cycle across `{ hook }` dependencies -> E0133.
    let mut cycle_listing = WorkspaceListing::new();
    cycle_listing.script(&RelPath::new("hooks/a.sh").unwrap(), "#!/bin/sh");
    cycle_listing.script(&RelPath::new("hooks/b.sh").unwrap(), "#!/bin/sh");
    assert_eq!(
        refused(
            "[hooks]\na = { run = \"hooks/a.sh\", inputs = [{ hook = \"b\" }] }\nb = { run = \"hooks/b.sh\", inputs = [{ hook = \"a\" }] }\n",
            &lock_of(&[]),
            &cycle_listing
        ),
        [Code::Declaration(DeclarationCode::HookCycle)]
    );
}

// claim: MAN-16
#[test]
fn whole_directory_link_forms_and_overlaps() {
    use gripsack_manifest::diag::FileId;
    use gripsack_manifest::home::WholeSource;

    let parse_codes = |toml: &str| -> Vec<Code> {
        gripsack_manifest::read(FileId(0), toml)
            .unwrap_err()
            .diagnostics()
            .iter()
            .map(|d| d.code)
            .collect()
    };

    // Valid `{ link = "plugins/sample/", whole = true }` canonicalizes away single trailing `/`.
    let mut listing = WorkspaceListing::new();
    let sample = RelPath::new("plugins/sample").unwrap();
    listing.whole_source(&sample, WholeSource::Directory);
    let plan = planned(
        "[files]\n\"~/.config/app/plugin\" = { link = \"plugins/sample/\", whole = true, exclude = [\"*.tmp\"] }\n",
        &lock_of(&[]),
        None,
        &listing,
    );
    assert_eq!(
        rows(&plan),
        vec![(
            "~/.config/app/plugin".to_owned(),
            Mode::Link,
            "whole:plugins/sample".to_owned(),
        )]
    );
    let wanted = wanted(&must_read(
        "[files]\n\"~/.config/app/plugin\" = { link = \"plugins/sample/\", whole = true }\n",
    ));
    assert_eq!(wanted.whole_trees, vec![sample.clone()]);
    assert!(wanted.trees.is_empty());

    // `whole = false` is ordinary per-leaf expansion.
    let mut leaf_listing = WorkspaceListing::new();
    leaf_listing.leaf("plugins/sample/a.txt", Leaf::File { executable: false });
    let expanded = planned(
        "[files]\n\"~/.config/app/plugin\" = { link = \"plugins/sample\", whole = false }\n",
        &lock_of(&[]),
        None,
        &leaf_listing,
    );
    assert_eq!(
        rows(&expanded),
        vec![(
            "~/.config/app/plugin/a.txt".to_owned(),
            Mode::Link,
            "plugins/sample/a.txt".to_owned(),
        )]
    );

    // Refusals on non-link forms (E0102), non-bool (E0103), double slash (E0106).
    assert_eq!(
        parse_codes("[files]\n\"~/.p\" = { copy = \"plugins/sample\", whole = true }\n"),
        [Code::File(FileCode::UnknownKey)]
    );
    assert_eq!(
        parse_codes("[files]\n\"~/.p\" = { block = \"plugins/sample\", whole = true }\n"),
        [Code::File(FileCode::UnknownKey)]
    );
    assert_eq!(
        parse_codes(
            "[tools]\nt = \"path:tools/t\"\n[files]\n\"~/.p\" = { tool = \"t\", whole = true }\n"
        ),
        [Code::File(FileCode::UnknownKey)]
    );
    assert_eq!(
        parse_codes("[files]\n\"~/.p\" = { symlink = \"/opt/x\", whole = true }\n"),
        [Code::File(FileCode::UnknownKey)]
    );
    assert_eq!(
        parse_codes("[files]\n\"~/.p\" = { link = \"plugins/sample\", whole = \"yes\" }\n"),
        [Code::File(FileCode::WrongType)]
    );
    assert_eq!(
        parse_codes("[files]\n\"~/.p\" = { link = \"plugins/sample//\", whole = true }\n"),
        [Code::File(FileCode::InvalidPath)]
    );

    // Missing, file, symlink, and special sources -> E0126.
    for (src_kind, label) in [
        (None, "missing"),
        (Some(WholeSource::File), "file"),
        (Some(WholeSource::Symlink), "symlink"),
        (Some(WholeSource::Other), "other"),
    ] {
        let mut l = WorkspaceListing::new();
        if let Some(k) = src_kind {
            l.whole_source(&sample, k);
        }
        assert_eq!(
            refused(
                "[files]\n\"~/.config/plugin\" = { link = \"plugins/sample/\", whole = true }\n",
                &lock_of(&[]),
                &l
            ),
            [Code::Declaration(DeclarationCode::FilesSource)],
            "expected E0126 for {label}"
        );
    }

    // Intra-generation overlaps -> E0129:
    // 1. Descendant implicit `home/` file under whole link.
    let mut overlap_home = WorkspaceListing::new();
    overlap_home.whole_source(&sample, WholeSource::Directory);
    overlap_home.leaf(
        "home/.config/plugin/extra",
        Leaf::File { executable: false },
    );
    assert_eq!(
        refused(
            "[files]\n\"~/.config/plugin\" = { link = \"plugins/sample/\", whole = true }\n",
            &lock_of(&[]),
            &overlap_home
        ),
        [Code::Declaration(DeclarationCode::DestinationClash)]
    );

    // 2. Descendant `[files]` entry under whole link (case alias too).
    let mut overlap_rule = WorkspaceListing::new();
    overlap_rule.whole_source(&sample, WholeSource::Directory);
    overlap_rule.leaf("extra/a", Leaf::File { executable: false });
    assert_eq!(
        refused(
            "[files]\n\"~/.config/plugin\" = { link = \"plugins/sample/\", whole = true }\n\"~/.CONFIG/Plugin/a\" = { link = \"extra/a\" }\n",
            &lock_of(&[]),
            &overlap_rule
        ),
        [Code::Declaration(DeclarationCode::DestinationClash)]
    );

    // 3. Command inside a whole link at `~/.local/bin`.
    let mut cmd_listing = WorkspaceListing::new();
    cmd_listing.whole_source(&sample, WholeSource::Directory);
    let cmd_toml = "[tools]\nfoo = \"url:https://example.org/dist/foo\"\n[files]\n\"~/.local/bin\" = { link = \"plugins/sample/\", whole = true }\n";
    let cmd_manifest = must_read(cmd_toml);
    let cmd_lock = lock_of(&[block(&cmd_manifest, "foo", '1', r#"{ foo = "bin/foo" }"#)]);
    assert_eq!(
        refused(cmd_toml, &cmd_lock, &cmd_listing),
        [Code::Declaration(DeclarationCode::DestinationClash)]
    );

    // 4. Nested whole link inside another whole link.
    let mut nested_whole = WorkspaceListing::new();
    nested_whole.whole_source(&sample, WholeSource::Directory);
    let inner = RelPath::new("plugins/inner").unwrap();
    nested_whole.whole_source(&inner, WholeSource::Directory);
    assert_eq!(
        refused(
            "[files]\n\"~/.config/plugin\" = { link = \"plugins/sample/\", whole = true }\n\"~/.config/plugin/sub\" = { link = \"plugins/inner/\", whole = true }\n",
            &lock_of(&[]),
            &nested_whole
        ),
        [Code::Declaration(DeclarationCode::DestinationClash)]
    );
}

// claim: MAN-17
#[test]
fn shared_exclude() {
    use gripsack_manifest::home::WholeSource;
    let mut listing = WorkspaceListing::new();
    let f = Leaf::File { executable: false };
    // `home/` keeps `.venv` unless `[home] exclude` lists it.
    listing.leaf("home/.venv/keep", f);
    listing.leaf("home/.DS_Store", f);
    // Workspace `[files]` copy tree (with its own exclude too).
    listing.leaf("skills/run.py", f);
    listing.leaf("skills/.venv/bin/python", f);
    listing.leaf("skills/__pycache__/run.pyc", f);
    listing.leaf("skills/notes.bak", f);
    // Workspace `[files]` link tree in an environment.
    listing.leaf("nvim/init.lua", f);
    listing.leaf("nvim/__pycache__/a.pyc", f);
    listing.leaf("nvim/extra.tmp", f);
    // Single-file entry whose name happens to match a shared exclude glob: NOT filtered.
    listing.leaf("single/.DS_Store", f);
    // Whole-directory link tree: receives the union of `[files] exclude` and entry `exclude`.
    let whole_dir = RelPath::new("bundle").unwrap();
    listing.whole_source(&whole_dir, WholeSource::Directory);

    let with_shared = r#"
[home]
exclude = [".DS_Store"]

[files]
exclude = [".venv", "__pycache__"]
"~/.claude/skills" = { copy = "skills", exclude = ["*.bak"] }
"~/.single-ds" = { copy = "single/.DS_Store" }
"~/.bundle" = { link = "bundle/", whole = true, exclude = ["*.log"] }

[environments.work.files]
"~/.config/nvim" = { link = "nvim", exclude = ["*.tmp"] }
"#;
    let m = must_read(with_shared);
    let env = EnvName::new("work").unwrap();
    let plan = home_plan(&m, &lock_of(&[]), Some(&env), &listing).expect("valid plan");
    let dests: Vec<String> = plan
        .destinations
        .iter()
        .map(|d| d.destination.as_str().to_owned())
        .collect();
    assert_eq!(
        dests,
        vec![
            "~/.bundle",
            "~/.claude/skills/run.py",
            "~/.config/nvim/init.lua",
            "~/.single-ds",
            "~/.venv/keep",
        ],
        "expected shared exclude to filter copy/link trees without touching home/ or single-file entries"
    );

    // Whole-directory link carries the union of `[files] exclude` and its own `exclude`.
    let bundle = plan
        .destinations
        .iter()
        .find(|d| d.destination.as_str() == "~/.bundle")
        .expect("bundle destination");
    match &bundle.content {
        Content::WholeTree { exclude, .. } => {
            let globs: Vec<&str> = exclude.iter().map(Glob::as_str).collect();
            assert_eq!(globs, vec![".venv", "__pycache__", "*.log"]);
        }
        other => panic!("expected WholeTree, got {other:?}"),
    }

    // Without `[files] exclude`, the plan is identical to 1.0 (unfiltered trees).
    let without_shared = with_shared.replace("exclude = [\".venv\", \"__pycache__\"]\n", "");
    let m_plain = must_read(&without_shared);
    let plain_plan = home_plan(&m_plain, &lock_of(&[]), Some(&env), &listing).expect("plain plan");
    let plain_dests: Vec<String> = plain_plan
        .destinations
        .iter()
        .map(|d| d.destination.as_str().to_owned())
        .collect();
    assert!(plain_dests.contains(&"~/.claude/skills/.venv/bin/python".to_owned()));
    assert!(plain_dests.contains(&"~/.config/nvim/__pycache__/a.pyc".to_owned()));

    // `[environments.NAME.files] exclude` is refused with `E0102` naming `[files]`.
    let mut sources = Sources::new();
    let file = sources.add("gripsack.toml", "");
    let err = gripsack_manifest::read(file, "[environments.work.files]\nexclude = [\".venv\"]\n")
        .expect_err("expected E0102");
    assert_eq!(err.diagnostics().len(), 1);
    assert_eq!(err.diagnostics()[0].code, Code::File(FileCode::UnknownKey));
    assert!(
        err.diagnostics()[0]
            .help
            .as_deref()
            .is_some_and(|h| h.contains("[files]")),
        "got: {:?}",
        err.diagnostics()[0].help
    );
}

// claim: MAN-21
#[test]
fn seeds_absence_and_private_copies() {
    let lock = lock_of(&[]);
    let files = [
        "home/.state",
        "home/.old",
        "conf/one",
        "conf/tree/a",
        "conf/tree/sub/b",
        "conf/tree/skip.txt",
    ];
    let text = r#"
[files]
"~/.state" = "seed"
"~/.one" = { seed = "conf/one", private = true }
"~/.tree" = { seed = "conf/tree", exclude = ["*.txt"] }
"~/.token" = { copy = "conf/one", private = true }
"~/.open" = { copy = "conf/one", private = false }
"~/.none" = { absent = true }

[environments.work.files]
"~/.old" = { absent = true }
"~/.none" = { seed = "conf/one" }
"#;
    let of = |env: Option<&str>| -> Vec<(String, Mode, bool, String)> {
        let plan = planned(text, &lock, env, &listing(&files));
        rows(&plan)
            .into_iter()
            .zip(&plan.destinations)
            .map(|((destination, mode, from), d)| (destination, mode, d.private, from))
            .collect()
    };
    let row = |destination: &str, mode, private, from: &str| {
        (destination.to_owned(), mode, private, from.to_owned())
    };
    let shared = [
        row("~/.one", Mode::Seed, true, "conf/one"),
        row("~/.open", Mode::Copy, false, "conf/one"),
        row("~/.state", Mode::Seed, false, "home/.state"),
        row("~/.token", Mode::Copy, true, "conf/one"),
        row("~/.tree/a", Mode::Seed, false, "conf/tree/a"),
        row("~/.tree/sub/b", Mode::Seed, false, "conf/tree/sub/b"),
    ];
    let with = |more: [(String, Mode, bool, String); 2]| {
        let mut all: Vec<_> = shared.iter().cloned().chain(more).collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    };
    assert_eq!(
        of(None),
        with([
            row("~/.none", Mode::Absent, false, "absent"),
            row("~/.old", Mode::Link, false, "home/.old"),
        ])
    );
    // A later layer says otherwise, of a home file too.
    assert_eq!(
        of(Some("work")),
        with([
            row("~/.none", Mode::Seed, false, "conf/one"),
            row("~/.old", Mode::Absent, false, "absent"),
        ])
    );

    for (entry, code) in [
        ("{ absent = false }", FileCode::WrongType),
        ("{ absent = \"yes\" }", FileCode::WrongType),
        ("{ absent = true, private = true }", FileCode::UnknownKey),
        (
            "{ absent = true, copy = \"conf/one\" }",
            FileCode::WrongType,
        ),
        (
            "{ link = \"conf/one\", private = true }",
            FileCode::UnknownKey,
        ),
        (
            "{ block = \"conf/one\", private = true }",
            FileCode::UnknownKey,
        ),
        ("{ symlink = \"/x\", private = true }", FileCode::UnknownKey),
        ("{ copy = \"conf/one\", private = 1 }", FileCode::WrongType),
        (
            "{ seed = \"conf/one\", whole = true }",
            FileCode::UnknownKey,
        ),
    ] {
        assert_eq!(
            support::codes(&format!("[files]\n\"~/.x\" = {entry}\n")),
            [Code::File(code)],
            "{entry}"
        );
    }
}

// claim: MAN-22
#[test]
fn a_patch_owns_the_keys_it_names() {
    let files = ["patches/x.json", "conf/tree/a"];
    let keys = |entry: &str| {
        let plan = planned(
            &format!("[files]\n{entry}\n"),
            &lock_of(&[]),
            None,
            &listing(&files),
        );
        assert_eq!(plan.destinations.len(), 1);
        let at = plan.destinations.into_iter().next().unwrap();
        assert_eq!((at.mode, at.private), (Mode::Patch, false));
        match at.content {
            Content::Patch { format, keys } => (format, keys),
            other => panic!("{other:?}"),
        }
    };
    let inline = |keys: &[(&[&str], &str)]| {
        PatchKeys::Inline(
            keys.iter()
                .map(|(path, value)| {
                    let path = path.iter().map(|&name| name.to_owned()).collect();
                    (path, (*value).to_owned())
                })
                .collect(),
        )
    };
    // A table is a path, a quoted key is one name, an array is one value.
    assert_eq!(
        keys(
            r#""~/.a.json" = { patch = { theme = "a\"b", "editor.size" = 2, ui.bar = { on = true, at = [1, 2.5, { x = "y" }] } } }"#
        ),
        (
            Format::Json,
            inline(&[
                (&["theme"][..], r#""a\"b""#),
                (&["editor.size"], "2"),
                (&["ui", "bar", "on"], "true"),
                (&["ui", "bar", "at"], r#"[1, 2.5, {"x": "y"}]"#),
            ])
        )
    );
    assert_eq!(
        keys(r#""~/.a.toml" = { patch = { when = 2026-12-31, n = 1_000 } }"#),
        (
            Format::Toml,
            inline(&[(&["when"][..], "2026-12-31"), (&["n"], "1000")])
        )
    );
    assert_eq!(
        keys(
            r#""~/.gitconfig" = { patch = { user = { name = "A B" }, 'remote "o"'.url = "x" }, format = "ini" }"#
        ),
        (
            Format::Ini,
            inline(&[
                (&["user", "name"][..], "A B"),
                (&["remote \"o\"", "url"], "x")
            ])
        )
    );
    assert_eq!(
        keys(r#""~/.config/x.jsonc" = { patch = "patches/x.json" }"#),
        (
            Format::Json,
            PatchKeys::File(RelPath::new("patches/x.json").unwrap())
        )
    );

    for (at, entry, code) in [
        ("x", "{ patch = { a = 1 } }", FileCode::WrongType),
        (
            "x",
            "{ patch = { a = 1 }, format = \"yaml\" }",
            FileCode::WrongType,
        ),
        ("x.json", "{ patch = {} }", FileCode::WrongType),
        ("x.json", "{ patch = { a = {} } }", FileCode::WrongType),
        ("x.json", "{ patch = 1 }", FileCode::WrongType),
        ("x.json", "{ patch = \"../x\" }", FileCode::InvalidPath),
        (
            "x.json",
            "{ patch = { a = 2026-12-31 } }",
            FileCode::WrongType,
        ),
        ("x.json", "{ patch = { a = inf } }", FileCode::WrongType),
        ("x.ini", "{ patch = { a = [1] } }", FileCode::WrongType),
        (
            "x.ini",
            "{ patch = { a = { b = { c = 1 } } } }",
            FileCode::WrongType,
        ),
        ("x.ini", "{ patch = { a = \" b\" } }", FileCode::WrongType),
        ("x.ini", "{ patch = { \"a=b\" = 1 } }", FileCode::WrongType),
        (
            "x.json",
            "{ patch = { a = 1 }, private = true }",
            FileCode::UnknownKey,
        ),
        (
            "x.json",
            "{ patch = { a = 1 }, copy = \"y\" }",
            FileCode::WrongType,
        ),
        ("x.json", "\"patch\"", FileCode::WrongType),
    ] {
        assert_eq!(
            support::codes(&format!("[files]\n\"~/{at}\" = {entry}\n")),
            [Code::File(code)],
            "{entry}"
        );
    }
}
