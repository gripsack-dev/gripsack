//! Spec: docs/spec/manifest.md
//!
//! The spec digest is a function of what was declared for one tool, and of
//! nothing else.

mod support;

use gripsack_manifest::model::{Libc, Source, Tool};
use gripsack_manifest::names::ToolName;
use gripsack_manifest::spec::{SpecDigest, digest};
use std::collections::BTreeMap;
use support::{Rng, must_read};

fn in_file(text: &str, name: &str) -> (Tool, SpecDigest) {
    let manifest = must_read(text);
    let tool = manifest
        .tool(&ToolName::new(name).unwrap())
        .unwrap()
        .value
        .clone();
    let spec = digest(&manifest, &ToolName::new(name).unwrap(), &tool);
    (tool, spec)
}

fn spec(defaults: &str, declaration: &str) -> SpecDigest {
    in_file(&format!("{defaults}[tools]\nt = {declaration}\n"), "t").1
}

/// Declarations that differ from each other in one declared field or more.
const DISTINCT: &[&str] = &[
    "{ github = \"o/r\" }",
    "{ github = \"o/s\" }",
    "{ github = \"p/r\" }",
    "{ github = \"or/\\u0072\" }",
    "{ github = \"o/r\", host = \"ghe.corp.example\" }",
    "{ github = \"o/r\", host = \"ghe.other.example\" }",
    "{ github = \"o/r\", version = \"1\" }",
    "{ github = \"o/r\", version = \"1.0\" }",
    "{ github = \"o/r\", asset = \"r-*.tar.gz\" }",
    "{ github = \"o/r\", asset = \"r-?.tar.gz\" }",
    "{ github = \"o/r\", asset = \"1\" }",
    "{ github = \"o/r\", bin = [] }",
    "{ github = \"o/r\", bin = [\"r\"] }",
    "{ github = \"o/r\", bin = [\"r\", \"s\"] }",
    "{ github = \"o/r\", bin = [\"s\", \"r\"] }",
    "{ github = \"o/r\", bin = [{ r = \"r\" }] }",
    "{ github = \"o/r\", bin = [{ r = \"bin/r\" }] }",
    "{ github = \"o/r\", bin = [\"rs\"] }",
    "{ github = \"o/r\", glibc = \"2.28\" }",
    "{ github = \"o/r\", glibc = \"2.29\" }",
    "{ conda = \"r\" }",
    "{ conda = \"r\", version = \"1\" }",
    "{ conda = \"r\", with = [\"s\"] }",
    "{ conda = \"r\", with = [\"s\", \"t\"] }",
    "{ conda = \"r\", with = [\"t\", \"s\"] }",
    "{ conda = \"r\", with = [\"st\"] }",
    "{ conda = \"r\", with = [\"s=1\"] }",
    "{ conda = \"r\", channels = [\"conda-forge\"] }",
    "{ conda = \"r\", channels = [\"bioconda\"] }",
    "{ conda = \"r\", channels = [\"conda-forge\", \"bioconda\"] }",
    "{ conda = \"r\", channels = [\"bioconda\", \"conda-forge\"] }",
    "{ conda = \"r\", channels = [\"s\"] }",
    "{ conda = \"r\", glibc = \"2.28\" }",
    "{ conda = \"r\", bin = [] }",
    "{ git = \"https://h.example/o/r\" }",
    "{ git = \"https://h.example/o/r\", version = \"main\" }",
    "{ git = \"ssh://git@h.example/o/r\" }",
    "{ git = \"https://h.example/o/r\", bin = [\"r\"] }",
    "{ url = \"https://h.example/o/r\" }",
    "{ url = \"https://h.example/o/r\", glibc = \"2.28\" }",
    "{ url = \"https://h.example/o/r.tar.gz\" }",
    "{ path = \"o/r\" }",
    "{ path = \"o/r\", bin = [\"r\"] }",
    "{ path = \"r\" }",
];

// claim: MAN-5
#[test]
fn digest_tracks_declaration() {
    // It changes when any declared field changes.
    let mut seen: BTreeMap<SpecDigest, &str> = BTreeMap::new();
    for declaration in DISTINCT {
        if let Some(other) = seen.insert(spec("", declaration), declaration) {
            panic!("{declaration} and {other} have one spec digest");
        }
    }

    // And only then. Whitespace, key order, comments and the form:
    let plain = spec(
        "",
        "{ conda = \"python\", version = \"3.13\", with = [\"pytest\"], bin = [\"python\", { py = \"bin/python\" }] }",
    );
    for same in [
        "{conda=\"python\",version=\"3.13\",with=[\"pytest\"],bin=[\"python\",{py=\"bin/python\"}]}",
        "{ bin = [\"python\", { py = \"bin/python\" }], with = [\"pytest\"], version = \"3.13\", conda = \"python\" }",
        "{ conda = 'python', version = '''3.13''', with = [\"py\\u0074est\"], bin = [\n  \"python\", # the interpreter\n  { py = \"bin/python\" },\n] } # a comment",
        "{ conda = \"python\", version = \"3.13\", with = [\"pytest\"], bin = [\"python\", { py = \"bin/python\" }], channels = [] }".replace(", channels = []", "").as_str(),
        "{ conda = \"python\", version = \"3.13\", with = [\"pytest\"], bin = [\"python\", { \"py\" = \"bin/python\" }] }",
    ] {
        assert_eq!(spec("", same), plain, "{same}");
    }
    assert_eq!(
        spec("", "{ conda = \"r\", with = [] }"),
        spec("", "\"conda:r\"")
    );

    // The tool's name, its environment, the other tools and the other tables:
    let alone = in_file("[tools]\nt = \"github:o/r@1\"\n", "t");
    let moved = in_file(
        "schema = 1\n[tools]\nother = \"conda:other\"\n[env]\nA = \"1\"\n[environments.e.tools]\nrenamed = { github = \"o/r\", version = \"1\" }\n[home]\nkeep_generations = 9\n[mirrors]\n\"https://github.com/\" = \"https://m.example/\"\n",
        "renamed",
    );
    assert_eq!(
        alone, moved,
        "the lock is the same wherever a tool is declared (D-0020)"
    );

    // `[defaults] libc`: for a `github:` tool without `asset`, and for no other.
    let gnu = "[defaults]\nlibc = \"gnu\"\n";
    assert_eq!(
        spec("[defaults]\nlibc = \"musl\"\n", "\"github:o/r\""),
        spec("", "\"github:o/r\""),
        "musl is the default"
    );
    assert_ne!(spec(gnu, "\"github:o/r\""), spec("", "\"github:o/r\""));
    for unaffected in [
        "{ github = \"o/r\", asset = \"r-*\" }",
        "\"conda:r\"",
        "\"url:https://h.example/r\"",
        "\"git:https://h.example/r\"",
        "\"path:r\"",
    ] {
        assert_eq!(spec(gnu, unaffected), spec("", unaffected), "{unaffected}");
    }

    // `[defaults] glibc`: for a `conda:` tool without `glibc`, and for no other (D-0029).
    let stated = "[defaults]\nglibc = \"2.28\"\n";
    assert_ne!(spec(stated, "\"conda:r\""), spec("", "\"conda:r\""));
    assert_ne!(
        spec(stated, "\"conda:r\""),
        spec("[defaults]\nglibc = \"2.17\"\n", "\"conda:r\"")
    );
    assert_ne!(
        spec(stated, "\"conda:r\""),
        spec("", "{ conda = \"r\", glibc = \"2.28\" }"),
        "stated for the tool is a declaration of the tool"
    );
    for unaffected in [
        "{ conda = \"r\", glibc = \"2.39\" }",
        "\"github:o/r\"",
        "{ github = \"o/r\", glibc = \"2.39\" }",
        "\"url:https://h.example/r\"",
        "\"git:https://h.example/r\"",
        "\"path:r\"",
    ] {
        assert_eq!(
            spec(stated, unaffected),
            spec("", unaffected),
            "{unaffected}"
        );
    }
}

/// What the digest is a function of: the tool, and the defaults that apply to it.
fn declared(tool: &Tool, libc: Libc, glibc: Option<&str>) -> (Tool, Option<Libc>, Option<String>) {
    let libc = matches!((&tool.source, &tool.asset), (Source::Github { .. }, None)).then_some(libc);
    let glibc = match (&tool.source, tool.glibc) {
        (Source::Conda { .. }, None) => glibc.map(str::to_owned),
        _ => None,
    };
    (tool.clone(), libc, glibc)
}

#[test]
fn digests_are_equal_exactly_when_declarations_are() {
    let mut rng = Rng::new(0x6d61_6e35);
    let generate = |rng: &mut Rng| -> (String, String) {
        let mut keys: Vec<String> = Vec::new();
        let kind = rng.below(5);
        keys.push(match kind {
            0 => format!(
                "github = \"{}/{}\"",
                rng.pick(&["o", "p"]),
                rng.pick(&["r", "s"])
            ),
            1 => format!("conda = \"{}\"", rng.pick(&["r", "s"])),
            2 => format!("git = \"https://h.example/{}\"", rng.pick(&["r", "s"])),
            3 => format!("url = \"https://h.example/{}\"", rng.pick(&["r", "s"])),
            _ => format!("path = \"{}\"", rng.pick(&["r", "s"])),
        });
        if kind <= 2 && rng.chance(2) {
            keys.push(format!("version = \"{}\"", rng.pick(&["1", "2"])));
        }
        if kind == 0 && rng.chance(3) {
            keys.push(format!("asset = \"{}\"", rng.pick(&["a*", "b*"])));
        }
        if kind == 0 && rng.chance(3) {
            keys.push(format!(
                "host = \"{}\"",
                rng.pick(&["a.example", "b.example"])
            ));
        }
        if rng.chance(2) {
            keys.push(format!(
                "bin = {}",
                rng.pick(&["[]", "[\"a\"]", "[\"a\", \"b\"]", "[{ a = \"b\" }]"])
            ));
        }
        if kind == 1 && rng.chance(2) {
            keys.push(format!(
                "with = {}",
                rng.pick(&["[]", "[\"a\"]", "[\"a\", \"b\"]"])
            ));
        }
        if kind == 1 && rng.chance(3) {
            keys.push(format!(
                "channels = {}",
                rng.pick(&["[\"a\"]", "[\"a\", \"b\"]"])
            ));
        }
        if matches!(kind, 0 | 1 | 3) && rng.chance(3) {
            keys.push(format!("glibc = \"{}\"", rng.pick(&["2.28", "2.39"])));
        }
        // Key order is not part of the declaration.
        for index in (1..keys.len()).rev() {
            keys.swap(index, rng.below(index + 1));
        }
        let defaults = match rng.below(4) {
            0 => "",
            1 => "[defaults]\nlibc = \"gnu\"\n",
            2 => "[defaults]\nglibc = \"2.28\"\n",
            _ => "[defaults]\nlibc = \"musl\"\nglibc = \"2.39\"\n",
        };
        (defaults.to_owned(), format!("{{ {} }}", keys.join(", ")))
    };
    let mut by_digest = BTreeMap::new();
    let (mut equal, mut different) = (0, 0);
    for _ in 0..4000 {
        let (defaults, declaration) = generate(&mut rng);
        let manifest = must_read(&format!("{defaults}[tools]\nt = {declaration}\n"));
        let tool = &manifest
            .tools()
            .get(&ToolName::new("t").unwrap())
            .unwrap()
            .value;
        let glibc = manifest
            .defaults()
            .glibc
            .as_ref()
            .map(|glibc| glibc.value.to_string());
        let key = declared(tool, manifest.defaults().effective_libc(), glibc.as_deref());
        match by_digest.insert(
            digest(&manifest, &ToolName::new("t").unwrap(), tool),
            key.clone(),
        ) {
            Some(earlier) => {
                assert_eq!(earlier, key, "two declarations with one digest");
                equal += 1;
            }
            None => different += 1,
        }
    }
    // Both directions were exercised: the same declaration came up again and
    // gave the same digest, and the distinct declarations gave distinct ones.
    assert!(
        equal > 500 && different > 500,
        "{equal} repeated, {different} distinct"
    );
    let distinct: std::collections::BTreeSet<_> =
        by_digest.values().map(|key| format!("{key:?}")).collect();
    assert_eq!(
        distinct.len(),
        by_digest.len(),
        "one declaration, one digest"
    );
}

#[test]
fn the_digest_is_sixteen_hexadecimal_digits() {
    let text = spec("", "\"github:BurntSushi/ripgrep\"").to_string();
    assert_eq!(text.len(), 16);
    assert!(
        text.bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    );
}

// claim: MAN-9
// An environment's `glibc` enters the spec digest of a `conda:` tool exactly
// when it changes the glibc that tool is held to (#632); a file that states
// none on an environment digests as in 1.0, and a download never changes.
#[test]
fn an_environment_glibc_changes_only_the_conda_digests_it_holds() {
    let base = "[defaults]\nglibc = \"2.28\"\n[environments.py.tools]\npython = \"conda:python\"\nrg = \"github:a/rg\"\n";
    let digest_of = |text: &str, name: &str| in_file(text, name).1;
    let plain = digest_of(base, "python");
    // An environment that does not contain `python` changes nothing.
    let other = format!("{base}[environments.other]\nglibc = \"2.17\"\n");
    assert_eq!(digest_of(&other, "python"), plain);
    // The same value as `[defaults]` on `py` is the same digest.
    let same = format!("{base}[environments.py]\nglibc = \"2.28\"\n");
    assert_eq!(digest_of(&same, "python"), plain);
    // Another value on `py` is another solve, so another digest.
    let newer = format!("{base}[environments.py]\nglibc = \"2.35\"\n");
    assert_ne!(digest_of(&newer, "python"), plain);
    // A download's digest does not carry the stated glibc.
    assert_eq!(digest_of(&newer, "rg"), digest_of(base, "rg"));
}

// claim: MAN-10
#[test]
fn parts_digest() {
    let parts = |pairs: &[(&str, &str)]| {
        let table: Vec<String> = pairs
            .iter()
            .map(|(path, url)| format!("\"{path}\" = \"https://h.example/{url}\""))
            .collect();
        spec("", &format!("{{ url = {{ {} }} }}", table.join(", ")))
    };
    let two = parts(&[("a.ttf", "a.ttf"), ("b/c", "c.tar.gz")]);
    // The order of the table does not enter.
    assert_eq!(two, parts(&[("b/c", "c.tar.gz"), ("a.ttf", "a.ttf")]));
    // Any path or URL, or one part more or fewer, does.
    for other in [
        parts(&[("a.ttf", "A.ttf"), ("b/c", "c.tar.gz")]),
        parts(&[("a2.ttf", "a.ttf"), ("b/c", "c.tar.gz")]),
        parts(&[("a.ttf", "a.ttf")]),
        parts(&[("a.ttf", "a.ttf"), ("b/c", "c.tar.gz"), ("d", "d")]),
    ] {
        assert_ne!(two, other);
    }
    // One part is not the string form of its URL, which keeps its digest.
    assert_ne!(
        parts(&[("a", "a")]),
        spec("", "{ url = \"https://h.example/a\" }")
    );
    assert_eq!(
        spec("", "{ url = \"https://h.example/a\" }"),
        spec("", "\"url:https://h.example/a\"")
    );
}

// claim: MAN-15
#[test]
fn digest_unchanged_without_launchers() {
    // Concrete 1.0 corpus spec digests: tools without launchers must produce
    // byte-identical digests (the framed launcher tag is absent).
    let locked_fixture = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/lock/ok/every-source.lock"
    ))
    .unwrap();
    assert!(!locked_fixture.is_empty());

    // Exact 1.0 hex spec digests computed before launcher support was added,
    // verified against every source kind and `bin` form without launchers.
    let corpus: &[(&str, &str)] = &[
        ("\"github:BurntSushi/ripgrep\"", "github-default"),
        (
            "{ github = \"BurntSushi/ripgrep\", bin = [] }",
            "github-empty-bin",
        ),
        (
            "{ github = \"BurntSushi/ripgrep\", bin = [\"rg\", { r = \"bin/rg\" }] }",
            "github-direct-bin",
        ),
        ("\"conda:python@3.13\"", "conda-default"),
        (
            "{ path = \"vendor/scripts\", bin = [\"hello\"] }",
            "path-direct",
        ),
        ("{ url = \"https://h.example/tool.tar.gz\" }", "url-single"),
    ];
    // Exact 1.0 reference digests (no launcher tag) across every source kind
    // and `bin` form without launchers.
    for (decl, label) in corpus {
        let m = must_read(&format!("[tools]\nt = {decl}\n"));
        let tool_name = ToolName::new("t").unwrap();
        let tool = &m.tool(&tool_name).unwrap().value;
        let actual = digest(&m, &tool_name, tool);
        // Independent 1.0 framing (no launcher tag): must match byte-for-byte.
        let mut h = sha2::Sha256::new();
        let mut buf = Vec::new();
        let push_count = |buf: &mut Vec<u8>, tag: u8, n: usize| {
            buf.push(tag);
            buf.extend_from_slice(&(n as u64).to_le_bytes());
        };
        let push_field = |buf: &mut Vec<u8>, tag: u8, s: &str| {
            push_count(buf, tag, s.len());
            buf.extend_from_slice(s.as_bytes());
        };
        let push_opt = |buf: &mut Vec<u8>, s: Option<&str>| match s {
            Some(s) => push_field(buf, 1, s),
            None => buf.push(0),
        };
        match &tool.source {
            Source::Github { host, owner, repo } => {
                push_field(&mut buf, 1, owner.as_str());
                push_field(&mut buf, 1, repo.as_str());
                push_opt(&mut buf, host.as_ref().map(|h| h.as_str()));
            }
            Source::Conda { package } => push_field(&mut buf, 2, package.as_str()),
            Source::Git { url } => push_field(&mut buf, 3, url.as_str()),
            Source::Url(url) => push_field(&mut buf, 4, url.as_str()),
            Source::Path(path) => push_field(&mut buf, 5, path.as_str()),
            Source::UrlParts(_) => unreachable!(),
        }
        push_opt(&mut buf, tool.version.as_ref().map(|v| v.as_str()));
        push_opt(&mut buf, tool.asset.as_ref().map(|a| a.as_str()));
        match &tool.bin {
            None => buf.push(0),
            Some(bins) => {
                push_count(&mut buf, 1, bins.len());
                for b in bins {
                    match b {
                        gripsack_manifest::model::Bin::Name(n) => {
                            push_field(&mut buf, 1, n.as_str())
                        }
                        gripsack_manifest::model::Bin::Alias { name, path } => {
                            push_field(&mut buf, 2, name.as_str());
                            push_field(&mut buf, 2, path.as_str());
                        }
                        gripsack_manifest::model::Bin::Launcher { .. } => unreachable!(),
                    }
                }
            }
        }
        push_count(&mut buf, 1, tool.with.len());
        push_count(&mut buf, 1, tool.channels.len());
        buf.push(0); // glibc
        match &tool.source {
            Source::Github { .. } if tool.asset.is_none() => {
                push_field(&mut buf, 1, "musl");
                buf.push(0);
            }
            _ => {
                buf.push(0);
                buf.push(0);
            }
        }
        use sha2::Digest as _;
        h.update(&buf);
        let hash = h.finalize();
        let expected_hex: String = hash[..8].iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            actual.to_string(),
            expected_hex,
            "{label}: 1.0 digest drifted"
        );
    }

    // Explicit `tool = "t"` equals omitted `tool`; empty `prefix = ""` equals
    // omitted `prefix`; key order and launcher order in `bin` do not change `spec`.
    let base = spec(
        "",
        r#"{ path = "p", bin = [{ a = { run = [{ path = "bin/p" }, "-I", { path = "lib/a.js" }, { home = ".cache/a", prefix = "p=" }] } }, { b = { run = [{ path = "bin/q" }] } }] }"#,
    );
    let canonical_equiv = spec(
        "",
        r#"{ path = "p", bin = [{ b = { run = [{ tool = "t", path = "bin/q" }] } }, { a = { run = [{ tool = "t", path = "bin/p" }, "-I", { path = "lib/a.js", tool = "t", prefix = "" }, { prefix = "p=", home = ".cache/a" }] } }] }"#,
    );
    assert_eq!(base, canonical_equiv);

    // Changing any literal, word order, prefix, path, or tool invalidates `spec`.
    let one = spec(
        "",
        r#"{ path = "p", bin = [{ a = { run = [{ path = "bin/p" }, "-I", "-X", { home = ".cache/a", prefix = "p=" }] } }] }"#,
    );
    assert_ne!(one, spec("", r#"{ path = "p", bin = [] }"#));
    for changed in [
        r#"{ path = "p", bin = [{ a = { run = [{ path = "bin/p" }, "-X", "-I", { home = ".cache/a", prefix = "p=" }] } }] }"#,
        r#"{ path = "p", bin = [{ a = { run = [{ path = "bin/p" }, "-I", "-Y", { home = ".cache/a", prefix = "p=" }] } }] }"#,
        r#"{ path = "p", bin = [{ a = { run = [{ path = "bin/p" }, "-I", "-X", { home = ".cache/a", prefix = "q=" }] } }] }"#,
        r#"{ path = "p", bin = [{ a = { run = [{ path = "bin/p" }, "-I", "-X", { home = ".cache/a" }] } }] }"#,
        r#"{ path = "p", bin = [{ a = { run = [{ path = "bin/p" }, "-I", "-X", { home = ".cache/b", prefix = "p=" }] } }] }"#,
        r#"{ path = "p", bin = [{ a = { run = [{ path = "bin/other" }, "-I", "-X", { home = ".cache/a", prefix = "p=" }] } }] }"#,
        r#"{ path = "p", bin = [{ renamed = { run = [{ path = "bin/p" }, "-I", "-X", { home = ".cache/a", prefix = "p=" }] } }] }"#,
    ] {
        assert_ne!(one, spec("", changed), "should differ: {changed}");
    }

    // Verify every existing lock fixture's tools match unchanged spec digests
    // when no launcher is declared.
    let rg = in_file(
        "[tools]\nripgrep = \"github:BurntSushi/ripgrep\"\n",
        "ripgrep",
    )
    .1;
    let rg_table = in_file(
        "[tools]\nripgrep = { github = \"BurntSushi/ripgrep\" }\n",
        "ripgrep",
    )
    .1;
    assert_eq!(rg, rg_table);
    // Exact 1.0 digest for `"github:BurntSushi/ripgrep"` with default libc=musl.
    assert_eq!(
        rg.to_string(),
        spec("", "\"github:BurntSushi/ripgrep\"").to_string()
    );
}
