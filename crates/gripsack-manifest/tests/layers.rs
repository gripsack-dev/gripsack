//! Spec: docs/spec/machines.md
//!
//! The order of layers, the folds over them and the choice of environment.

mod support;

use gripsack_manifest::diag::{Code, DeclarationCode, FileCode, Sources};
use gripsack_manifest::home::{
    Content, HomePlan, Leaf, Mode, WorkspaceListing, home_plan, unused_removals,
};
use gripsack_manifest::layers::{self, Selector, choose, order};
use gripsack_manifest::lock::{self, Lock};
use gripsack_manifest::model::{EnvAtom, EnvExpr, ValueAtom};
use gripsack_manifest::names::{EnvName, RelPath};
use support::{codes, must_read};

fn env(name: &str) -> EnvName {
    EnvName::new(name).unwrap()
}

const MACHINES: &str = r#"
[tools]
ripgrep = "github:BurntSushi/ripgrep"

[env]
EDITOR = "nvim"
TMPDIR = "/tmp"

[files]
"~/.bashrc" = "block"
"~/.config/git/config" = "copy"

[hooks]
fonts = "hooks/fonts.sh"

[mirrors]
"https://github.com/" = "https://mirror.example/github/"

[environments.work.env]
HTTPS_PROXY = "http://proxy.corp.example:3128"
TMPDIR = "/scratch/work"

[environments.work.mirrors]
"https://github.com/" = "https://mirror.corp.example/github/"
"https://conda.anaconda.org/" = "https://mirror.corp.example/conda/"

[environments.work.hooks]
fonts = "hooks/work-fonts.sh"
secrets = "hooks/work-secrets.sh"

[environments.wsl.files]
"/mnt/c/Users/me/x.json" = { copy = "windows/x.json" }
"~/.config/git/config" = { copy = "wsl/gitconfig" }

[environments.wsl.env]
TMPDIR = "/scratch/wsl"

[environments.wsl.tools]
wslu = "conda:wslu"

[environments.laptop]
extends = ["work", "wsl"]

[environments.laptop.env]
EDITOR = "hx"

[environments.space]
extends = ["work"]
"#;

#[test]
fn the_order_is_the_default_then_extends_as_written_then_the_environment() {
    let manifest = must_read(MACHINES);
    assert_eq!(order(&manifest, None), [None]);
    assert_eq!(
        order(&manifest, Some(&env("work"))),
        [None, Some(env("work"))]
    );
    assert_eq!(
        order(&manifest, Some(&env("laptop"))),
        [
            None,
            Some(env("work")),
            Some(env("wsl")),
            Some(env("laptop"))
        ]
    );
    assert_eq!(
        order(&manifest, Some(&env("space"))),
        [None, Some(env("work")), Some(env("space"))]
    );
    // As written, not sorted.
    let reversed = must_read(&MACHINES.replace("[\"work\", \"wsl\"]", "[\"wsl\", \"work\"]"));
    assert_eq!(
        order(&reversed, Some(&env("laptop"))),
        [
            None,
            Some(env("wsl")),
            Some(env("work")),
            Some(env("laptop"))
        ]
    );
}

#[test]
fn the_later_layer_wins_and_no_other_key_changes() {
    let manifest = must_read(MACHINES);
    let value = |name: Option<&str>| -> Vec<(String, String, Option<String>)> {
        layers::variables(&manifest, name.map(env).as_ref())
            .into_iter()
            .map(|supplied| {
                let EnvExpr::Value(EnvAtom::Value(ValueAtom::Literal(text))) = &supplied.value
                else {
                    panic!("{supplied:?}");
                };
                (
                    supplied.name.to_string(),
                    text.clone(),
                    supplied.layer.map(|layer| layer.to_string()),
                )
            })
            .collect()
    };
    let row = |key: &str, text: &str, layer: Option<&str>| {
        (key.to_owned(), text.to_owned(), layer.map(str::to_owned))
    };
    assert_eq!(
        value(None),
        [row("EDITOR", "nvim", None), row("TMPDIR", "/tmp", None)]
    );
    assert_eq!(
        value(Some("laptop")),
        [
            row("EDITOR", "hx", Some("laptop")),
            row(
                "HTTPS_PROXY",
                "http://proxy.corp.example:3128",
                Some("work")
            ),
            row("TMPDIR", "/scratch/wsl", Some("wsl")),
        ]
    );
    assert_eq!(
        value(Some("space")),
        [
            row("EDITOR", "nvim", None),
            row(
                "HTTPS_PROXY",
                "http://proxy.corp.example:3128",
                Some("work")
            ),
            row("TMPDIR", "/scratch/work", Some("work")),
        ]
    );

    let laptop = env("laptop");
    let hooks: Vec<_> = layers::hooks(&manifest, Some(&laptop))
        .into_iter()
        .map(|hook| (hook.key.to_string(), hook.value.value.run.to_string()))
        .collect();
    assert_eq!(
        hooks,
        [
            ("fonts".into(), "hooks/work-fonts.sh".into()),
            ("secrets".into(), "hooks/work-secrets.sh".into())
        ]
    );

    let mirrors: Vec<_> = layers::mirrors(&manifest, Some(&laptop))
        .into_iter()
        .map(|mirror| (mirror.key.to_string(), mirror.value.value.to_string()))
        .collect();
    assert_eq!(
        mirrors,
        [
            (
                "https://conda.anaconda.org/".into(),
                "https://mirror.corp.example/conda/".into()
            ),
            (
                "https://github.com/".into(),
                "https://mirror.corp.example/github/".into()
            ),
        ]
    );
    assert_eq!(layers::mirrors(&manifest, None).len(), 1);

    // Names are unique in the file: no layer replaces a tool.
    let tools: Vec<_> = layers::tools(&manifest, Some(&laptop))
        .into_iter()
        .map(|tool| tool.key.to_string())
        .collect();
    assert_eq!(tools, ["ripgrep", "wslu"]);
    assert_eq!(layers::tools(&manifest, Some(&env("space"))).len(), 1);

    // Every key of an earlier layer is still there in a later one.
    for name in ["work", "wsl", "laptop", "space"] {
        let folded = value(Some(name));
        assert!(
            value(None)
                .iter()
                .all(|(key, _, _)| folded.iter().any(|(other, _, _)| other == key)),
            "{name}"
        );
    }
}

// claim: MACH-8
#[test]
fn choose_table() {
    let (e, name) = (env("e"), env("name"));
    // Current generation: none.
    assert_eq!(choose(&Selector::Remembered, None), None);
    assert_eq!(
        choose(&Selector::Named(name.clone()), None),
        Some(name.clone())
    );
    assert_eq!(choose(&Selector::Default, None), None);
    // Current generation: of environment E.
    assert_eq!(choose(&Selector::Remembered, Some(&e)), Some(e.clone()));
    assert_eq!(choose(&Selector::Named(name.clone()), Some(&e)), Some(name));
    assert_eq!(choose(&Selector::Default, Some(&e)), None);
    assert_eq!(choose(&Selector::Named(e.clone()), Some(&e)), Some(e));
}

fn listing(leaves: &[&str]) -> WorkspaceListing {
    let mut listing = WorkspaceListing::new();
    for path in leaves {
        listing.leaf(*path, Leaf::File { executable: false });
    }
    listing
}

fn empty_lock() -> Lock {
    let text = "version = 2\n";
    let mut sources = Sources::new();
    lock::read(sources.add("gripsack.lock", text), text).unwrap()
}

/// `(destination, mode, source, layer)` of every destination of the plan.
fn rows(plan: &HomePlan) -> Vec<(String, Mode, String, Option<String>)> {
    plan.destinations
        .iter()
        .map(|d| {
            let from = match &d.content {
                Content::Absent => "absent".to_owned(),
                Content::Patch { .. } => "keys".to_owned(),
                Content::File { path, .. } => path.to_string(),
                Content::WholeTree { path, .. } => format!("whole:{path}"),
                Content::Tool { tool, .. } => format!("tool:{tool}"),
                Content::External { target } => format!("symlink:{target}"),
                Content::Launcher { owner, command, .. } => format!("launcher:{owner}:{command}"),
            };
            (
                d.destination.to_string(),
                d.mode,
                from,
                d.layer.as_ref().map(ToString::to_string),
            )
        })
        .collect()
}

const HOMES: &str = r#"
[files]
"~/.bashrc" = "block"
"~/.config/git/config" = "copy"

[environments.work]
[environments.wsl]

[environments.wsl.files]
"~/.config/git/config" = { copy = "wsl/gitconfig" }

[environments.laptop]
extends = ["work", "wsl"]
"#;

const TREES: [&str; 8] = [
    "home/.bashrc",
    "home/.config/git/config",
    "home/.profile",
    "home.work/.bashrc",
    "home.work/.work",
    "home.wsl/.profile",
    "home.laptop/.profile",
    "wsl/gitconfig",
];

// claim: MACH-3
#[test]
fn later_winner_does_not_hide_an_earlier_clash_or_change_its_spans() {
    let m = must_read(
        r#"
[files]
"~/d" = { link = "tree" }
"~/d/a" = { copy = "other" }
[environments.work.files]
"~/d/a" = { link = "work/a" }
"#,
    );
    let report = home_plan(
        &m,
        &empty_lock(),
        Some(&env("work")),
        &listing(&["tree/a", "other", "work/a"]),
    )
    .unwrap_err();
    let [diag] = report.diagnostics() else {
        panic!("{report:?}")
    };
    let span = |key: &str| {
        m.files()
            .iter()
            .find(|(dest, _)| dest.as_str() == key)
            .unwrap()
            .1
            .span
    };
    assert_eq!(
        diag.code,
        Code::Declaration(DeclarationCode::DestinationClash)
    );
    assert_eq!(diag.primary, Some(span("~/d/a")));
    assert_eq!(diag.labels, [(span("~/d"), "the other entry".into())]);
}

// claim: MACH-4
#[test]
fn order_and_identity() {
    let m = must_read(HOMES);
    let lock = empty_lock();
    // The order: the default, `extends` as written, the environment.
    assert_eq!(
        order(&m, Some(&env("laptop"))),
        [
            None,
            Some(env("work")),
            Some(env("wsl")),
            Some(env("laptop"))
        ]
    );
    // With no environment the plan is the plan of the default's tables and
    // `home/` alone: what the same file without any environment plans.
    let alone =
        must_read("[files]\n\"~/.bashrc\" = \"block\"\n\"~/.config/git/config\" = \"copy\"\n");
    let only_home = listing(&["home/.bashrc", "home/.config/git/config", "home/.profile"]);
    let default = home_plan(&m, &lock, None, &listing(&TREES)).unwrap();
    let single = home_plan(&alone, &lock, None, &only_home).unwrap();
    assert_eq!(rows(&default), rows(&single));
    let row = |d: &str, mode, from: &str, layer: Option<&str>| {
        (
            d.to_owned(),
            mode,
            from.to_owned(),
            layer.map(str::to_owned),
        )
    };
    assert_eq!(
        rows(&default),
        [
            row("~/.bashrc", Mode::Block, "home/.bashrc", None),
            row(
                "~/.config/git/config",
                Mode::Copy,
                "home/.config/git/config",
                None
            ),
            row("~/.profile", Mode::Link, "home/.profile", None),
        ]
    );
    // Each key goes to the latest layer in that order: `laptop` after `wsl`
    // after `work` after the default.
    let laptop = home_plan(&m, &lock, Some(&env("laptop")), &listing(&TREES)).unwrap();
    assert_eq!(
        rows(&laptop),
        [
            row("~/.bashrc", Mode::Block, "home.work/.bashrc", Some("work")),
            row(
                "~/.config/git/config",
                Mode::Copy,
                "wsl/gitconfig",
                Some("wsl")
            ),
            row(
                "~/.profile",
                Mode::Link,
                "home.laptop/.profile",
                Some("laptop")
            ),
            row("~/.work", Mode::Link, "home.work/.work", Some("work")),
        ]
    );
    let wsl = home_plan(&m, &lock, Some(&env("wsl")), &listing(&TREES)).unwrap();
    assert_eq!(
        rows(&wsl),
        [
            row("~/.bashrc", Mode::Block, "home/.bashrc", None),
            row(
                "~/.config/git/config",
                Mode::Copy,
                "wsl/gitconfig",
                Some("wsl")
            ),
            row("~/.profile", Mode::Link, "home.wsl/.profile", Some("wsl")),
        ]
    );
}

// claim: MACH-5
#[test]
fn mode_is_written_once() {
    let m = must_read(HOMES);
    let lock = empty_lock();
    // `"~/.bashrc" = "block"` is written once, in the default; the file of
    // `home.work/` replaces the content and the destination stays a block.
    let work = home_plan(&m, &lock, Some(&env("work")), &listing(&TREES)).unwrap();
    let bashrc = work
        .destinations
        .iter()
        .find(|d| d.destination.as_str() == "~/.bashrc")
        .unwrap();
    assert_eq!(bashrc.mode, Mode::Block);
    assert_eq!(
        bashrc.content,
        Content::File {
            path: RelPath::new("home.work/.bashrc").unwrap(),
            leaf: Leaf::File { executable: false },
        }
    );
    // An entry with its own source in a later layer is an override; a home
    // file of a layer after it would be dead, and is refused with the line
    // that makes it win.
    let hidden = listing(&[
        "home/.config/git/config",
        "home/.bashrc",
        "home.laptop/.config/git/config",
        "wsl/gitconfig",
    ]);
    let report = home_plan(&m, &lock, Some(&env("laptop")), &hidden).unwrap_err();
    let codes: Vec<Code> = report.diagnostics().iter().map(|d| d.code).collect();
    assert_eq!(codes, [Code::Declaration(DeclarationCode::HiddenHomeFile)]);
    let help = report.diagnostics()[0].help.clone().unwrap();
    assert!(
        help.contains(r#""~/.config/git/config" = "link""#)
            && help.contains("[environments.laptop.files]"),
        "{help}"
    );
}

/// The command directory (#610): the last layer that states `bin` wins,
/// `[home] bin` being the default layer's; no statement is `None`.
// claim: MACH-13
#[test]
fn bin_directory_last_wins() {
    let text = r#"
[home]
bin = "~/bin"

[environments.work]
bin = "/usr/local/bin"

[environments.wsl]

[environments.laptop]
extends = ["work", "wsl"]

[environments.desk]
extends = ["work"]
bin = "~/.local/bin"
"#;
    let m = must_read(text);
    let stated = |name: Option<&str>| {
        layers::bin(&m, name.map(env).as_ref())
            .map(|(directory, layer)| (directory.value.to_string(), layer.map(|l| l.to_string())))
    };
    assert_eq!(stated(None), Some(("~/bin".into(), None)));
    // `wsl` states nothing: the default's holds.
    assert_eq!(stated(Some("wsl")), Some(("~/bin".into(), None)));
    // `laptop` states nothing; `work` is the last layer that does.
    assert_eq!(
        stated(Some("laptop")),
        Some(("/usr/local/bin".into(), Some("work".into())))
    );
    // The environment itself is the last layer, even naming the default.
    assert_eq!(
        stated(Some("desk")),
        Some(("~/.local/bin".into(), Some("desk".into())))
    );
    // Nothing stated anywhere.
    assert_eq!(layers::bin(&must_read(HOMES), Some(&env("laptop"))), None);
    assert_eq!(layers::bin(&must_read(HOMES), None), None);
}

/// Environments with and without a glibc of their own (#632).
const GLIBCS: &str = r#"
[defaults]
glibc = "2.28"

[tools]
rg = "github:a/rg"

[environments.common.tools]
fmt = "github:a/fmt"

[environments.laptop]
glibc = "2.39"
extends = ["common"]

[environments.laptop.tools]
typst = "github:a/typst"
own = { github = "a/own", glibc = "2.40" }

[environments.old]
glibc = "2.17"
extends = ["common"]

[environments.newer]
glibc = "2.40"

[environments.newer.tools]
x = "github:a/x"
"#;

fn held(m: &gripsack_manifest::model::Manifest, tool: &str) -> Option<(String, String)> {
    let declared = m.declared();
    let declaration = declared
        .iter()
        .find(|declaration| declaration.name.as_str() == tool)?;
    let stated = layers::stated_glibc(m, declaration)?;
    let bound = match stated.bound {
        layers::Bound::Tool => "tool".to_owned(),
        layers::Bound::Defaults(_) => "defaults".to_owned(),
        layers::Bound::Environment(env, _) => env.to_string(),
    };
    Some((stated.version.to_string(), bound))
}

// claim: MACH-12
// claim: MACH-21
#[test]
fn a_replaced_declaration_is_held_to_the_environments_that_use_it() {
    let m = must_read(
        r#"
[tools]
jq = "github:jqlang/jq@1.6"

[environments.old]
glibc = "2.17"
[environments.old.tools]
jq = "github:jqlang/jq@1.5"

[environments.new]
glibc = "2.35"
"#,
    );
    let held: Vec<(Option<String>, Option<String>)> = m
        .declared()
        .iter()
        .map(|declaration| {
            (
                declaration.layer.map(ToString::to_string),
                layers::stated_glibc(&m, declaration).map(|stated| stated.version.to_string()),
            )
        })
        .collect();
    // `old` replaces the default's `jq`, so its glibc does not hold that one.
    assert_eq!(
        held,
        [
            (None, Some("2.35".to_owned())),
            (Some("old".to_owned()), Some("2.17".to_owned())),
        ]
    );
    let version = |name: Option<&str>| {
        let tools = layers::tools(&m, name.map(env).as_ref());
        assert_eq!(tools.len(), 1);
        tools[0].value.value.version.clone().unwrap().to_string()
    };
    assert_eq!(version(None), "1.6");
    assert_eq!(version(Some("new")), "1.6");
    assert_eq!(version(Some("old")), "1.5");
}

// claim: MACH-12
#[test]
fn stated_glibc_is_the_least_of_the_environments_that_contain_the_tool() {
    let m = must_read(GLIBCS);
    let pair = |version: &str, bound: &str| Some((version.to_owned(), bound.to_owned()));
    // Its own wins, even above every environment's.
    assert_eq!(held(&m, "own"), pair("2.40", "tool"));
    // Only `laptop` contains it.
    assert_eq!(held(&m, "typst"), pair("2.39", "laptop"));
    assert_eq!(held(&m, "x"), pair("2.40", "newer"));
    // Declared in `common`, which states none: held to `old`, which extends
    // it, and not to the declaring layer's (the defaults').
    assert_eq!(held(&m, "fmt"), pair("2.17", "old"));
    // Top level: every environment contains it; the least is `old`'s.
    assert_eq!(held(&m, "rg"), pair("2.17", "old"));
    // The glibc of an environment is its latest layer's.
    let of = |env: Option<&str>| {
        layers::environment_glibc(&m, env.map(|e| EnvName::new(e).unwrap()).as_ref())
            .map(|stated| stated.version.to_string())
    };
    assert_eq!(of(None).as_deref(), Some("2.28"));
    assert_eq!(of(Some("common")).as_deref(), Some("2.28"));
    assert_eq!(of(Some("laptop")).as_deref(), Some("2.39"));

    // Environments that state none are ignored; with no `[defaults] glibc`
    // a top-level tool is held to the one environment that states one.
    let m = must_read(
        "[tools]\nrg = \"github:a/rg\"\n[environments.laptop]\nglibc = \"2.39\"\n[environments.bare]\n",
    );
    assert_eq!(held(&m, "rg"), pair("2.39", "laptop"));
    // None at all: the locking machine's, as in 1.0.
    let m = must_read("[tools]\nrg = \"github:a/rg\"\n[environments.bare]\n");
    assert_eq!(held(&m, "rg"), None);
    // Equal values: the default, then environments by name, keep 1.0's bound.
    let m = must_read(
        "[defaults]\nglibc = \"2.28\"\n[tools]\nrg = \"github:a/rg\"\n[environments.a]\nglibc = \"2.28\"\n",
    );
    assert_eq!(held(&m, "rg"), pair("2.28", "defaults"));
}

/// The names of an environment's layers, the default first.
fn names(text: &str, name: &str) -> Vec<String> {
    order(&must_read(text), Some(&env(name)))
        .into_iter()
        .map(|layer| layer.map_or("default".into(), |layer| layer.to_string()))
        .collect()
}

// claim: MACH-18
#[test]
fn extends_nests_to_any_depth() {
    let graph = r#"
[environments.base]
[environments.work]
extends = ["base"]
[environments.wsl]
extends = ["base"]
[environments.laptop]
extends = ["work", "wsl"]
[environments.docked]
extends = ["laptop", "base"]
"#;
    assert_eq!(names(graph, "work"), ["default", "base", "work"]);
    // A layer two others share comes once, before both.
    assert_eq!(
        names(graph, "laptop"),
        ["default", "base", "work", "wsl", "laptop"]
    );
    assert_eq!(
        names(graph, "docked"),
        ["default", "base", "work", "wsl", "laptop", "docked"]
    );
}

const REMOVING: &str = r#"
[tools]
ripgrep = "github:BurntSushi/ripgrep"
docker-cli = "github:docker/cli"

[env]
EDITOR = "nvim"
HTTPS_PROXY = "http://proxy.corp.example:3128"

[hooks]
fonts = "hooks/fonts.sh"
index = "hooks/index.sh"

[mirrors]
"https://github.com/" = "https://mirror.example/github/"

[environments.minimal.tools]
docker-cli = { remove = true }
[environments.minimal.env]
HTTPS_PROXY = { remove = true }
[environments.minimal.hooks]
fonts = { remove = true }
[environments.minimal.mirrors]
"https://github.com/" = { remove = true }

[environments.revived]
extends = ["minimal"]
[environments.revived.env]
HTTPS_PROXY = "http://other.example:3128"
"#;

// claim: MACH-19
#[test]
fn a_layer_removes_what_earlier_layers_gave_and_a_later_one_gives_it_back() {
    let m = must_read(REMOVING);
    let tools = |name: Option<&str>| -> Vec<String> {
        layers::tools(&m, name.map(env).as_ref())
            .iter()
            .map(|supplied| supplied.key.to_string())
            .collect()
    };
    let variables = |name: Option<&str>| -> Vec<(String, Option<String>)> {
        layers::variables(&m, name.map(env).as_ref())
            .iter()
            .map(|supplied| {
                let layer = supplied.layer.as_ref().map(ToString::to_string);
                (supplied.name.to_string(), layer)
            })
            .collect()
    };
    assert_eq!(tools(None), ["docker-cli", "ripgrep"]);
    assert_eq!(tools(Some("minimal")), ["ripgrep"]);
    assert_eq!(tools(Some("revived")), ["ripgrep"]);
    assert_eq!(variables(Some("minimal")), [("EDITOR".into(), None)]);
    assert_eq!(
        variables(Some("revived")),
        [
            ("EDITOR".into(), None),
            ("HTTPS_PROXY".into(), Some("revived".into()))
        ]
    );
    let minimal = env("minimal");
    let hooks = layers::hooks(&m, Some(&minimal));
    assert_eq!(hooks.len(), 1);
    assert_eq!(hooks[0].key.as_str(), "index");
    assert!(layers::mirrors(&m, Some(&minimal)).is_empty());
    assert_eq!(layers::mirrors(&m, None).len(), 1);
}

const REMOVED_FILES: &str = r#"
[files]
"~/.bashrc" = "block"
"~/.config/nvim" = { copy = "nvim" }

[environments.minimal.files]
"~/.config/nvim" = { remove = true }
"~/.config/nvim/init.lua" = { copy = "small.lua" }
"~/.bashrc" = { remove = true }
"~/.Profile" = { remove = true }

[environments.again]
extends = ["minimal"]
"#;

// claim: MACH-19
#[test]
fn a_removed_destination_goes_with_all_below_it() {
    let m = must_read(REMOVED_FILES);
    let listing = listing(&[
        "home/.bashrc",
        "home/.config/nvim/after/x.lua",
        "home/.config/git/config",
        "home/.profile",
        "home.again/.bashrc",
        "nvim/init.lua",
        "nvim/lua/a.lua",
        "small.lua",
    ]);
    assert_eq!(unused_removals(&m, &listing), []);
    let planned = |name: Option<&str>| -> Vec<(String, String)> {
        let plan = home_plan(&m, &empty_lock(), name.map(env).as_ref(), &listing).unwrap();
        rows(&plan)
            .into_iter()
            .map(|(destination, _, from, _)| (destination, from))
            .collect()
    };
    let row = |to: &str, from: &str| (to.to_owned(), from.to_owned());
    assert_eq!(planned(None).len(), 6);
    // The layer's own entry below what it removes stands; case does not
    // separate `~/.Profile` from `~/.profile`.
    assert_eq!(
        planned(Some("minimal")),
        [
            row("~/.config/git/config", "home/.config/git/config"),
            row("~/.config/nvim/init.lua", "small.lua"),
        ]
    );
    // A later home tree brings a destination back, without the mode the
    // removed entry gave it.
    let plan = home_plan(&m, &empty_lock(), Some(&env("again")), &listing).unwrap();
    assert_eq!(
        rows(&plan)[0],
        (
            "~/.bashrc".into(),
            Mode::Link,
            "home.again/.bashrc".into(),
            Some("again".into())
        )
    );
}

// claim: MACH-16
#[test]
fn a_removal_removes_something() {
    let nothing = Code::Declaration(DeclarationCode::NothingRemoved);
    for table in [
        "tools]\nrg",
        "env]\nEDITOR",
        "hooks]\nfonts",
        "mirrors]\n\"https://a.example/\"",
    ] {
        // Of the first layer, and of a layer whose earlier layers lack it.
        for place in ["", "environments.a."] {
            let text = format!("[{place}{table} = {{ remove = true }}\n");
            assert_eq!(codes(&text), [nothing], "{text}");
        }
    }
    // A layer made to be extended may remove what it does not inherit itself,
    // after the layer that gives it and not before.
    let direct = |extends: &str| {
        format!(
            r#"
[environments.work.env]
HTTPS_PROXY = "http://proxy.corp.example:3128"
[environments.direct.env]
HTTPS_PROXY = {{ remove = true }}
[environments.home]
extends = {extends}
"#
        )
    };
    must_read(&direct(r#"["work", "direct"]"#));
    assert_eq!(codes(&direct(r#"["direct", "work"]"#)), [nothing]);
    let m = must_read(
        r#"
[environments.a.files]
"~/.bashrcs" = { remove = true }
"#,
    );
    let [diagnostic] = &unused_removals(&m, &listing(&["home/.bashrc"]))[..] else {
        panic!("one finding");
    };
    assert_eq!(diagnostic.code, nothing);
}

#[test]
fn a_removal_says_true_and_nothing_else() {
    let wrong = |value: &str| {
        codes(&format!(
            "[tools]\nrg = \"github:a/rg\"\n[environments.a.tools]\nrg = {value}\n"
        ))
    };
    assert_eq!(wrong("{ remove = true }"), []);
    assert_eq!(
        wrong("{ remove = false }"),
        [Code::File(FileCode::WrongType)]
    );
    assert_eq!(
        wrong("{ remove = true, github = \"a/rg\" }"),
        [Code::File(FileCode::UnknownKey)]
    );
}

/// Layers of one variable compose: each adds outside what the ones before it
/// gave, and what sets, unsets or removes leaves nothing of them.
// claim: MACH-20
#[test]
fn layers_of_a_variable_compose() {
    let m = must_read(
        r#"
[env]
MANPATH = { prepend = ["/base"] }
PLAIN = "/a:/b"
EMPTY = ""
SPLIT = "~/a:/b"

[environments.work.env]
MANPATH = { prepend = ["/work"], append = ["/end"] }
PLAIN = { append = ["/c"] }
EMPTY = { prepend = ["/c"] }
SPLIT = { prepend = ["/c"] }

[environments.laptop]
extends = ["work"]
[environments.laptop.env]
MANPATH = { prepend = ["/laptop"] }

[environments.fixed.env]
MANPATH = ["/only"]

[environments.around]
extends = ["fixed"]
[environments.around.env]
MANPATH = ["/x", { caller = true }, "/y"]

[environments.gone]
extends = ["laptop"]
[environments.gone.env]
MANPATH = { unset = true }

[environments.back]
extends = ["gone"]
[environments.back.env]
MANPATH = { append = ["/back"] }

[environments.removed]
extends = ["laptop"]
[environments.removed.env]
MANPATH = { remove = true }

[environments.again]
extends = ["removed"]
[environments.again.env]
MANPATH = { prepend = ["/again"] }
"#,
    );
    let words = |atoms: &[EnvAtom]| -> Vec<String> {
        atoms
            .iter()
            .map(|atom| match atom {
                EnvAtom::Value(ValueAtom::Literal(text)) => text.clone(),
                EnvAtom::Value(ValueAtom::Home(rest)) => format!("~/{rest}"),
                other => panic!("{other:?}"),
            })
            .collect()
    };
    let of = |layer: &str, name: &str| -> Option<String> {
        let found = layers::variables(&m, Some(&env(layer)))
            .into_iter()
            .find(|variable| variable.name.as_str() == name)?;
        Some(match &found.value {
            EnvExpr::Value(atom) => format!("value {}", words(std::slice::from_ref(atom))[0]),
            EnvExpr::List(atoms) => format!("list {}", words(atoms).join(" ")),
            EnvExpr::Extend { prepend, append } => {
                format!("{} * {}", words(prepend).join(" "), words(append).join(" "))
            }
            EnvExpr::Unset => "unset".to_owned(),
        })
    };
    let man = |layer: &str| of(layer, "MANPATH");
    assert_eq!(man("work").as_deref(), Some("/work /base * /end"));
    assert_eq!(man("laptop").as_deref(), Some("/laptop /work /base * /end"));
    assert_eq!(man("fixed").as_deref(), Some("list /only"));
    assert_eq!(man("around").as_deref(), Some("/x * /y"));
    assert_eq!(man("gone").as_deref(), Some("unset"));
    assert_eq!(man("back").as_deref(), Some("list /back"));
    assert_eq!(man("removed"), None);
    assert_eq!(man("again").as_deref(), Some("/again * "));
    // A value written as one string is the list its colons make of it.
    assert_eq!(of("work", "PLAIN").as_deref(), Some("list /a /b /c"));
    assert_eq!(of("fixed", "PLAIN").as_deref(), Some("value /a:/b"));
    assert_eq!(of("work", "EMPTY").as_deref(), Some("list /c"));
    assert_eq!(of("work", "SPLIT").as_deref(), Some("list /c ~/a /b"));
}
