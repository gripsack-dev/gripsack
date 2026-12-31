//! Spec: docs/spec/env.md
//!
//! `resolve`: the join of a manifest and a hand-written lock. Membership by
//! layers, every fact from the lock (`MAN-8`), the command clash (`ENV-2`),
//! the host check (`E0401`) and the name of the prepared environment.

mod support;

use gripsack_manifest::diag::{Code, Diagnostic, LockCode, Sources, WorkspaceCode};
use gripsack_manifest::lock::{self, Lock};
use gripsack_manifest::model::{EnvAtom, EnvExpr, Manifest, ValueAtom};
use gripsack_manifest::names::{CommandName, EnvName, ToolName, VarName};
use gripsack_manifest::resolve::{HostFacts, ResolvedEnv, resolve};
use gripsack_manifest::spec;
use support::{covered, must_read};

const DOTFILES: &str = r#"
[tools]
ripgrep = "github:BurntSushi/ripgrep"
jq = "url:https://example.org/dist/jq"

[env]
EDITOR = "nvim"
CACHE = "~/.cache/tools"

[environments.cpp.tools]
gcc = { github = "example/gcc", bin = ["gcc"] }

[environments.cpp.env]
EDITOR = "hx"
CC = "gcc"
"#;

/// A block as `grip lock` writes one for a download: `tree` is sixty-four
/// times `digit`, and the commands are `bin`.
fn block(m: &Manifest, name: &str, digit: char, bin: &str, more: &str) -> String {
    let tool = m.tool(&ToolName::new(name).unwrap()).unwrap();
    let spec = spec::digest(m, &ToolName::new(name).unwrap(), &tool.value);
    let tree: String = std::iter::repeat_n(digit, 64).collect();
    format!(
        r#"
[[tool]]
name = "{name}"
source = "url:https://example.org/dist/{name}"
spec = "{spec}"
inferred = ["strip", "bin", "abi"]

[tool.linux-x86_64]
url = "https://example.org/dist/{name}"
sha256 = "c84d384f2a25cca2a8fde5eb61b0f81f728e5f778a232211b176ea80143877bc"
tree = "{tree}"
strip = 0
bin = {bin}
{more}"#
    )
}

fn lock_of(blocks: &[String]) -> Lock {
    let text = format!("version = 1\n{}", blocks.concat());
    let mut sources = Sources::new();
    lock::read(sources.add("gripsack.lock", text.as_str()), &text)
        .unwrap_or_else(|report| panic!("{text}\n{}", support::render(&text, &report)))
}

fn dotfiles() -> (Manifest, Lock) {
    let m = must_read(DOTFILES);
    let lock = lock_of(&[
        block(&m, "gcc", 'a', r#"{ gcc = "bin/gcc" }"#, ""),
        block(&m, "jq", 'b', r#"{ jq = "jq" }"#, ""),
        block(&m, "ripgrep", 'c', r#"{ rg = "rg" }"#, ""),
    ]);
    (m, lock)
}

fn env(name: &str) -> EnvName {
    EnvName::new(name).unwrap()
}

fn host() -> HostFacts {
    HostFacts {
        glibc: Some((2, 39)),
        libraries: ["libgcc_s.so.1".to_owned()].into(),
    }
}

fn commands(resolved: &ResolvedEnv) -> Vec<&str> {
    resolved.commands.keys().map(CommandName::as_str).collect()
}

fn refused(m: &Manifest, lock: &Lock, name: Option<&EnvName>, host: &HostFacts) -> Vec<Diagnostic> {
    resolve(m, lock, name, host)
        .unwrap_err()
        .diagnostics()
        .to_vec()
}

#[test]
fn a_named_environment_is_the_default_and_its_own() {
    let (m, lock) = dotfiles();
    let default = resolve(&m, &lock, None, &host()).unwrap();
    assert_eq!(default.label(), "default");
    assert_eq!(commands(&default), ["jq", "rg"]);
    let cpp = resolve(&m, &lock, Some(&env("cpp")), &host()).unwrap();
    assert_eq!(cpp.label(), "cpp");
    assert_eq!(commands(&cpp), ["gcc", "jq", "rg"]);
    let names: Vec<&str> = cpp.tools.iter().map(|tool| tool.name.as_str()).collect();
    assert_eq!(names, ["gcc", "jq", "ripgrep"]);

    // The later layer's value wins; `~/` is kept for the launch to expand.
    let literal = |text: &str| {
        Some(EnvExpr::Value(EnvAtom::Value(ValueAtom::Literal(
            text.to_owned(),
        ))))
    };
    let var = |resolved: &ResolvedEnv, name: &str| {
        resolved.vars.get(&VarName::new(name).unwrap()).cloned()
    };
    assert_eq!(var(&default, "EDITOR"), literal("nvim"));
    assert_eq!(var(&cpp, "EDITOR"), literal("hx"));
    assert_eq!(var(&cpp, "CC"), literal("gcc"));
    assert_eq!(var(&default, "CC"), None);
    assert_eq!(
        var(&cpp, "CACHE"),
        Some(EnvExpr::Value(EnvAtom::Value(ValueAtom::Home(
            ".cache/tools".into()
        ))))
    );
}

// claim: MAN-8
#[test]
fn no_guessing() {
    let (m, lock) = dotfiles();
    let resolved = resolve(&m, &lock, None, &host()).unwrap();
    // Every fact is the lock's: the tree, the path of the program.
    let rg = resolved
        .commands
        .get(&CommandName::new("rg").unwrap())
        .unwrap();
    assert_eq!(rg.tool.as_str(), "ripgrep");
    assert_eq!(rg.tree.unwrap().to_string(), "c".repeat(64));
    assert_eq!(rg.path.as_str(), "rg");
    let ripgrep = &resolved.tools[1];
    assert_eq!(Some(&ripgrep.locked), lock.tool(&ripgrep.name));

    // A tool the lock does not hold is an error at its declaration.
    let without = lock_of(&[block(&m, "jq", 'b', r#"{ jq = "jq" }"#, "")]);
    let found = refused(&m, &without, None, &host());
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].code, Code::Lock(LockCode::LockNotSettled));
    assert!(found[0].message.contains("`ripgrep`"), "{found:#?}");
    assert!(found[0].message.contains("not in the lock"), "{found:#?}");
    assert_eq!(
        covered(DOTFILES, found[0].primary.unwrap()),
        r#""github:BurntSushi/ripgrep""#
    );
    // A tool of another environment is not asked for.
    resolve(
        &m,
        &lock_of(&[
            block(&m, "jq", 'b', "{}", ""),
            block(&m, "ripgrep", 'c', "{}", ""),
        ]),
        None,
        &host(),
    )
    .unwrap();

    // A block locked for another declaration answers for nothing.
    let edited = must_read(&DOTFILES.replace("BurntSushi/ripgrep", "BurntSushi/ripgrep@14"));
    let found = refused(&edited, &lock, None, &host());
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].code, Code::Lock(LockCode::LockNotSettled));
    assert!(found[0].message.contains("changed since"), "{found:#?}");

    // An empty lock: one finding per tool of the environment, none guessed.
    let found = refused(&m, &Lock::default(), Some(&env("cpp")), &host());
    assert_eq!(found.len(), 3, "{found:#?}");
}

// claim: ENV-2
#[test]
fn command_clash() {
    let m = must_read(DOTFILES);
    let lock = lock_of(&[
        block(&m, "gcc", 'a', r#"{ gcc = "bin/gcc", rg = "bin/rg" }"#, ""),
        block(&m, "jq", 'b', r#"{ jq = "jq" }"#, ""),
        block(&m, "ripgrep", 'c', r#"{ rg = "rg" }"#, ""),
    ]);
    // The two tools are in one environment only when it is `cpp`.
    resolve(&m, &lock, None, &host()).unwrap();
    let found = refused(&m, &lock, Some(&env("cpp")), &host());
    assert_eq!(found.len(), 1, "{found:#?}");
    let clash = &found[0];
    assert_eq!(clash.code, Code::Lock(LockCode::CommandClash));
    assert_eq!(
        clash.message,
        "`gcc` and `ripgrep` both expose the command `rg`"
    );
    assert_eq!(
        covered(DOTFILES, clash.primary.unwrap()),
        r#""github:BurntSushi/ripgrep""#
    );
    assert_eq!(
        covered(DOTFILES, clash.labels[0].0),
        r#"{ github = "example/gcc", bin = ["gcc"] }"#
    );
    assert_eq!(
        clash.help.as_deref(),
        Some(
            "give one of them another name: `bin = [{ NAME = \"rg\" }]` in `ripgrep`, or `bin = []` to expose none"
        )
    );
}

#[test]
fn a_tool_the_host_cannot_run_is_refused() {
    let m = must_read(DOTFILES);
    let needs = "glibc = \"2.38\"\nhost_libraries = [\"libgcc_s.so.1\", \"libz.so.1\"]\n";
    let lock = lock_of(&[
        block(&m, "jq", 'b', r#"{ jq = "jq" }"#, ""),
        block(&m, "ripgrep", 'c', r#"{ rg = "rg" }"#, needs),
    ]);
    let all = HostFacts {
        glibc: Some((2, 38)),
        libraries: ["libgcc_s.so.1".to_owned(), "libz.so.1".to_owned()].into(),
    };
    resolve(&m, &lock, None, &all).unwrap();

    // 2.9 is older than 2.38: the parts are numbers.
    let old = HostFacts {
        glibc: Some((2, 9)),
        ..all.clone()
    };
    let found = refused(&m, &lock, None, &old);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].code, Code::Workspace(WorkspaceCode::HostCannotRun));
    assert_eq!(
        found[0].message,
        "this machine cannot run `ripgrep`: it needs glibc 2.38, and this machine has 2.9"
    );

    let unknown = HostFacts {
        glibc: None,
        ..all.clone()
    };
    let found = refused(&m, &lock, None, &unknown);
    assert_eq!(found[0].code, Code::Workspace(WorkspaceCode::HostCannotRun));
    assert!(
        found[0]
            .message
            .ends_with("this machine's glibc version could not be determined")
    );

    let found = refused(&m, &lock, None, &host());
    assert_eq!(found[0].code, Code::Workspace(WorkspaceCode::HostCannotRun));
    assert_eq!(
        found[0].message,
        "this machine cannot run `ripgrep`: this machine does not have libz.so.1"
    );
}

// A lock made for a newer glibc than the file states is refused by
// `resolve` itself, offline and whatever the machine: for exactly the tools
// that need more, each against its own `glibc` before `[defaults] glibc`
// (docs/spec/lock.md, "A stated glibc is checked again by `resolve`").
#[test]
fn a_tool_locked_for_more_than_the_stated_glibc_is_refused() {
    let text = r#"
[defaults]
glibc = "2.28"

[tools]
ripgrep = "github:BurntSushi/ripgrep"
jq = "url:https://example.org/dist/jq"

[environments.cpp.tools]
gcc = { github = "example/gcc", bin = ["gcc"], glibc = "2.39" }
"#;
    let m = must_read(text);
    let lock = lock_of(&[
        block(
            &m,
            "gcc",
            'a',
            r#"{ gcc = "bin/gcc" }"#,
            "glibc = \"2.34\"\n",
        ),
        block(&m, "jq", 'b', r#"{ jq = "jq" }"#, "glibc = \"2.17\"\n"),
        block(&m, "ripgrep", 'c', r#"{ rg = "rg" }"#, "glibc = \"2.31\"\n"),
    ]);
    // Every machine says the same, also one with a newer glibc or none.
    for glibc in [Some((2, 39)), Some((2, 17)), None] {
        let facts = HostFacts {
            glibc,
            ..HostFacts::default()
        };
        for name in [None, Some(env("cpp"))] {
            let found: Vec<Diagnostic> = refused(&m, &lock, name.as_ref(), &facts)
                .into_iter()
                .filter(|diagnostic| diagnostic.code == Code::Lock(LockCode::GlibcTooNew))
                .collect();
            assert_eq!(found.len(), 1, "{glibc:?} {name:?}: {found:#?}");
            assert_eq!(
                found[0].message,
                "`ripgrep` is locked for glibc 2.31, and the file states glibc 2.28 for it"
            );
        }
    }
    // As numbers: 2.9 is older than 2.28.
    let lock = lock_of(&[
        block(&m, "jq", 'b', r#"{ jq = "jq" }"#, "glibc = \"2.9\"\n"),
        block(&m, "ripgrep", 'c', r#"{ rg = "rg" }"#, ""),
    ]);
    resolve(&m, &lock, None, &host()).unwrap();
    // Without a stated glibc nothing is checked but the machine's.
    let m = must_read("[tools]\njq = \"url:https://example.org/dist/jq\"\n");
    let lock = lock_of(&[block(
        &m,
        "jq",
        'b',
        r#"{ jq = "jq" }"#,
        "glibc = \"2.38\"\n",
    )]);
    resolve(&m, &lock, None, &host()).unwrap();
}

#[test]
fn an_environment_the_file_does_not_have_is_named_with_those_it_has() {
    let (m, lock) = dotfiles();
    let found = refused(&m, &lock, Some(&env("rust")), &host());
    assert_eq!(found.len(), 1);
    assert_eq!(
        found[0].code,
        Code::Workspace(WorkspaceCode::NoSuchEnvironment)
    );
    assert_eq!(found[0].message, "unknown environment `rust`");
    assert_eq!(
        found[0].help.as_deref(),
        Some("the file has `default`, `cpp`")
    );
}

#[test]
fn the_digest_names_commands_and_variables_and_nothing_else() {
    let (m, lock) = dotfiles();
    let default = resolve(&m, &lock, None, &host()).unwrap();
    let cpp = resolve(&m, &lock, Some(&env("cpp")), &host()).unwrap();
    assert_ne!(default.digest, cpp.digest);
    assert_eq!(default.digest.to_string().len(), 64);
    // The same file and lock on another host: the same directory.
    let elsewhere = HostFacts {
        glibc: Some((2, 41)),
        ..host()
    };
    assert_eq!(
        resolve(&m, &lock, None, &elsewhere).unwrap().digest,
        default.digest
    );

    // Another tree, another path, another value: another directory.
    let changed = |m: &Manifest, lock: &Lock| resolve(m, lock, None, &host()).unwrap().digest;
    let moved = lock_of(&[
        block(&m, "jq", 'b', r#"{ jq = "jq" }"#, ""),
        block(&m, "ripgrep", 'd', r#"{ rg = "rg" }"#, ""),
    ]);
    assert_ne!(changed(&m, &moved), default.digest);
    let renamed = lock_of(&[
        block(&m, "jq", 'b', r#"{ jq = "jq" }"#, ""),
        block(&m, "ripgrep", 'c', r#"{ rg = "bin/rg" }"#, ""),
    ]);
    assert_ne!(changed(&m, &renamed), default.digest);
    let value = must_read(&DOTFILES.replace("\"nvim\"", "\"vi\""));
    assert_ne!(changed(&value, &lock), default.digest);
    // A literal `~x` is not a path under the home.
    let literal = must_read(&DOTFILES.replace("~/.cache/tools", ".cache/tools"));
    assert_ne!(changed(&literal, &lock), default.digest);
}

// An environment's `glibc` holds the tools it contains, and no other (#632):
// lowering `space`'s glibc under a settled lock refuses exactly the tools
// `space` contains, the same in every environment and on every machine, and
// the help names the line to edit.
// claim: LOCK-20
#[test]
fn an_environment_glibc_holds_only_the_tools_it_contains() {
    let file = |space: &str| {
        format!(
            r#"
[defaults]
glibc = "2.28"

[tools]
jq = "url:https://example.org/dist/jq"

[environments.common.tools]
fmt = "url:https://example.org/dist/fmt"

[environments.laptop]
glibc = "2.39"
extends = ["common"]

[environments.laptop.tools]
typst = "url:https://example.org/dist/typst"

[environments.space]
glibc = "{space}"
extends = ["common"]
"#
        )
    };
    let settled = |m: &Manifest| {
        lock_of(&[
            block(m, "fmt", 'a', r#"{ fmt = "fmt" }"#, "glibc = \"2.28\"\n"),
            block(m, "jq", 'b', r#"{ jq = "jq" }"#, "glibc = \"2.17\"\n"),
            block(
                m,
                "typst",
                'c',
                r#"{ typst = "typst" }"#,
                "glibc = \"2.39\"\n",
            ),
        ])
    };
    // laptop-only `typst` needs 2.39 and passes; nothing is refused.
    let m = must_read(&file("2.28"));
    let lock = settled(&m);
    for name in [None, Some(env("laptop")), Some(env("space"))] {
        resolve(&m, &lock, name.as_ref(), &host()).unwrap();
    }
    // `space` lowered to 2.17 under the same lock: `fmt` (in `common`, which
    // `space` extends) is now too new for it, in every environment that
    // contains it, since the lock is one; `jq` (2.17) and `typst` (laptop
    // only) are not refused, and `default` does not contain `fmt`.
    let lowered = must_read(&file("2.17"));
    resolve(&lowered, &lock, None, &host()).unwrap();
    for glibc in [Some((2, 39)), Some((2, 17)), None] {
        let facts = HostFacts {
            glibc,
            ..HostFacts::default()
        };
        for name in [Some(env("laptop")), Some(env("space"))] {
            let found: Vec<Diagnostic> = refused(&lowered, &lock, name.as_ref(), &facts)
                .into_iter()
                .filter(|diagnostic| diagnostic.code == Code::Lock(LockCode::GlibcTooNew))
                .collect();
            assert_eq!(found.len(), 1, "{glibc:?} {name:?}: {found:#?}");
            assert_eq!(
                found[0].message,
                "`fmt` is locked for glibc 2.28, and the file states glibc 2.17 for it"
            );
            assert_eq!(
                found[0].help.as_deref(),
                Some(
                    "`grip update fmt` locks a build for glibc 2.17 or older; or raise `glibc` in `[environments.space]`"
                )
            );
            assert_eq!(found[0].labels.len(), 1);
            assert_eq!(
                found[0].labels[0].1,
                "the glibc of `space`, which contains `fmt`"
            );
        }
    }
}

// #942: an environment's name on disk separates what gives another value and
// joins two spellings of one.
#[test]
fn the_digest_follows_the_meaning_of_a_variable() {
    let digest = |value: &str| {
        let m = must_read(&format!("[env]\nMANPATH = {value}\n"));
        resolve(&m, &lock_of(&[]), None, &host()).unwrap().digest
    };
    let different = [
        r#""/a""#,
        r#"{ prepend = ["/a"] }"#,
        r#"{ append = ["/a"] }"#,
        r#"{ prepend = ["/a", "/b"] }"#,
        r#"{ prepend = ["/a"], append = ["/b"] }"#,
        r#"{ unset = true }"#,
        r#""~/a""#,
    ]
    .map(digest);
    for (i, one) in different.iter().enumerate() {
        assert!(!different[i + 1..].contains(one), "{i}");
    }
    for (one, other) in [
        (r#"{ prepend = ["/a"] }"#, r#"["/a", { caller = true }]"#),
        (r#""~/a""#, r#"{ home = "a" }"#),
        (r#""/a""#, r#"{ set = "/a" }"#),
    ] {
        assert_eq!(digest(one), digest(other), "{one} and {other}");
    }
}

// claim: ENV-17
#[test]
fn digest_unchanged_without_references() {
    let m = must_read(DOTFILES);
    let lock = lock_of(&[
        block(&m, "ripgrep", '1', r#"{ rg = "rg" }"#, ""),
        block(&m, "jq", '2', r#"{ jq = "jq" }"#, ""),
        block(&m, "gcc", '3', r#"{ gcc = "bin/gcc" }"#, ""),
    ]);
    let default = resolve(&m, &lock, None, &host()).unwrap();
    // Exact 1.0 SHA-256 framing for DOTFILES default (no tool references in [env]).
    use sha2::Digest;
    let mut expected = sha2::Sha256::new();
    expected.update(b"gripsack-env-v1\0");
    let frame = |h: &mut sha2::Sha256, tag: u8, bytes: &[u8]| {
        h.update([tag]);
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(bytes);
    };
    let t1 = [0x11u8; 32];
    let t2 = [0x22u8; 32];
    frame(&mut expected, b'c', b"jq");
    frame(&mut expected, b't', &t2);
    frame(&mut expected, b'p', b"jq");
    frame(&mut expected, b'c', b"rg");
    frame(&mut expected, b't', &t1);
    frame(&mut expected, b'p', b"rg");
    frame(&mut expected, b'v', b"CACHE");
    frame(&mut expected, b'h', b".cache/tools");
    frame(&mut expected, b'v', b"EDITOR");
    frame(&mut expected, b'l', b"nvim");
    let hex: String = expected
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(default.digest.to_string(), hex);

    // Adding a tool reference in [env] changes the digest and tracks the tool's tree.
    let with_ref = DOTFILES.replace(
        "CACHE = \"~/.cache/tools\"\n",
        "CACHE = \"~/.cache/tools\"\nRG_DIR = { tool = \"ripgrep\" }\n",
    );
    let m2 = must_read(&with_ref);
    let lock2 = lock_of(&[
        block(&m2, "ripgrep", '1', r#"{ rg = "rg" }"#, ""),
        block(&m2, "jq", '2', r#"{ jq = "jq" }"#, ""),
        block(&m2, "gcc", '3', r#"{ gcc = "bin/gcc" }"#, ""),
    ]);
    let lock3 = lock_of(&[
        block(&m2, "ripgrep", '4', r#"{ rg = "rg" }"#, ""),
        block(&m2, "jq", '2', r#"{ jq = "jq" }"#, ""),
        block(&m2, "gcc", '3', r#"{ gcc = "bin/gcc" }"#, ""),
    ]);
    let r2 = resolve(&m2, &lock2, None, &host()).unwrap();
    let r3 = resolve(&m2, &lock3, None, &host()).unwrap();
    assert_ne!(r2.digest, default.digest);
    assert_ne!(r2.digest, r3.digest);
}
