//! Spec: docs/spec/machines.md
//!
//! The order of layers, the folds over them and the choice of environment.

mod support;

use gripsack_manifest::layers::{self, Claim, Selector, choose, order, winners};
use gripsack_manifest::model::{EnvValue, FileRule, Origin};
use gripsack_manifest::names::EnvName;
use support::{Rng, must_read};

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
fn the_later_layer_wins_and_nothing_is_removed() {
    let manifest = must_read(MACHINES);
    let value = |name: Option<&str>| -> Vec<(String, String, Option<String>)> {
        layers::variables(&manifest, name.map(env).as_ref())
            .into_iter()
            .map(|supplied| {
                let EnvValue::Literal(text) = &supplied.value.value else {
                    panic!("{supplied:?}");
                };
                (
                    supplied.key.to_string(),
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

    // A `[files]` entry is replaced as a whole.
    let files = layers::files(&manifest, Some(&laptop));
    let entry = |destination: &str| {
        files
            .iter()
            .find(|file| file.key.as_str() == destination)
            .unwrap()
    };
    assert_eq!(files.len(), 3);
    assert_eq!(
        entry("~/.bashrc").value.value,
        FileRule::Block(Origin::Mirror)
    );
    assert_eq!(entry("~/.bashrc").layer, None);
    assert!(
        matches!(&entry("~/.config/git/config").value.value, FileRule::Copy(Origin::Workspace { path, .. }) if path.as_str() == "wsl/gitconfig")
    );
    assert_eq!(entry("~/.config/git/config").layer, Some(env("wsl")));

    // Tools only add.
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

/// The statement of machines.md, written the slow way.
fn reference(claims: &[Claim]) -> Vec<Claim> {
    let mut keys: Vec<u32> = claims.iter().map(|claim| claim.key).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .map(|key| Claim {
            key,
            layer: claims
                .iter()
                .filter(|claim| claim.key == key)
                .map(|claim| claim.layer)
                .max()
                .unwrap(),
        })
        .collect()
}

#[test]
fn winners_gives_each_key_once_to_its_latest_layer_in_any_order() {
    let mut rng = Rng::new(0x6d61_6368);
    assert!(winners(&[]).is_empty());
    for _ in 0..3000 {
        let mut claims: Vec<Claim> = (0..rng.below(40))
            .map(|_| Claim {
                key: rng.below(12) as u32,
                layer: rng.below(6) as u32,
            })
            .collect();
        let won = winners(&claims);
        assert_eq!(won, reference(&claims));
        assert!(
            won.iter().all(|claim| claims.contains(claim)),
            "a winner is a claim that was made"
        );
        assert!(
            won.windows(2).all(|pair| pair[0].key < pair[1].key),
            "once per key, ascending"
        );
        for index in (1..claims.len()).rev() {
            claims.swap(index, rng.below(index + 1));
        }
        assert_eq!(
            winners(&claims),
            won,
            "the order of the claims does not matter"
        );
    }
}
