//! Spec: docs/spec/lock.md
//!
//! The lock codec: the writer is a function of the data (`LOCK-6`), what a
//! newer `grip` wrote survives a read and a write (`LOCK-8`), a tool that
//! keeps its block keeps its bytes, the reader refuses what it cannot use
//! (`E0201`, `E0202`) and returns on every input, and the lock is compared
//! with a manifest by name and spec digest.

mod support;

use gripsack_manifest::diag::{Code, FileCode, LockCode, Report, Sources};
use gripsack_manifest::lock::{
    self, Fact, Lock, LockedLaunch, LockedLaunchArg, LockedLaunchProgram, LockedTool, Package,
    Platform, Trust,
};
use gripsack_manifest::model::Source;
use gripsack_manifest::names::{
    Channel, CommandName, GitUrl, GithubHost, HttpsUrl, Owner, PackageName, RelPath, Repo, Sha256,
    ToolName, Version, VersionKind, VersionReq,
};
use gripsack_manifest::spec::SpecDigest;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use support::Rng;

const NAME: &str = "gripsack.lock";

fn read(text: &str) -> Result<Lock, Report> {
    let mut sources = Sources::new();
    lock::read(sources.add(NAME, text), text)
}

fn must_read(text: &str) -> Lock {
    read(text).unwrap_or_else(|report| {
        panic!("{text}\ndoes not read:\n{}", support::render(text, &report))
    })
}

fn fixtures(directory: &str) -> Vec<(PathBuf, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/lock")
        .join(directory);
    let mut found: Vec<(PathBuf, String)> = std::fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "lock")
        })
        .map(|path| {
            let text = std::fs::read_to_string(&path).unwrap();
            (path, text)
        })
        .collect();
    found.sort();
    assert!(!found.is_empty());
    found
}

fn fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/lock/ok")
        .join(name);
    std::fs::read_to_string(path).unwrap()
}

/// The lock with every tool as if it had just been resolved: no block to
/// write back, so the writer lays every field out itself.
fn resolved_again(mut lock: Lock) -> Lock {
    for tool in &mut lock.tools {
        tool.raw = None;
    }
    lock
}

/// The one pin of `name`.
fn the<'a>(lock: &'a Lock, name: &str) -> &'a LockedTool {
    let mut found = lock.tools.iter().filter(|tool| tool.name.as_str() == name);
    let tool = found.next().unwrap();
    assert!(found.next().is_none());
    tool
}

fn sha256(rng: &mut Rng) -> Sha256 {
    let mut bytes = [0u8; 32];
    for chunk in bytes.chunks_mut(8) {
        chunk.copy_from_slice(&rng.next().to_le_bytes());
    }
    Sha256::from_bytes(bytes)
}

/// Any text, to show that quoting does not depend on what a version or a
/// library is called.
fn text(rng: &mut Rng) -> String {
    const PIECES: [&str; 14] = [
        "1.2.3", "v", "\"", "\\", "\n", "\t", "\u{1}", "\u{7f}", "é", "'", "#", " = ", "[[pin]]",
        "\u{85}",
    ];
    (0..rng.below(4) + 1).map(|_| *rng.pick(&PIECES)).collect()
}

fn platform(rng: &mut Rng, conda: bool) -> Platform {
    const COMMANDS: [&str; 5] = ["rg", "git-wip", "x.y", "g++", "python3"];
    const PATHS: [&str; 4] = ["rg", "bin/rg", "share/a b/c", "bin/g++"];
    let mut platform = Platform {
        url: Some(HttpsUrl::new("https://example.org/dist/tool-1.0.tar.gz").unwrap()),
        asset_id: rng.chance(3).then(|| rng.next() >> 1),
        sha256: Some(sha256(rng)),
        tree: Some(sha256(rng)),
        strip: Some(rng.below(3) as u32),
        glibc: rng.chance(2).then(|| Version::new("2.28").unwrap()),
        host_libraries: (0..rng.below(3)).map(|_| text(rng)).collect(),
        ..Platform::default()
    };
    for _ in 0..rng.below(4) {
        platform.bin.insert(
            CommandName::new(rng.pick(&COMMANDS)).unwrap(),
            RelPath::new(rng.pick(&PATHS)).unwrap(),
        );
    }
    if conda {
        platform.packages = (0..rng.below(3))
            .map(|_| Package {
                name: text(rng),
                version: text(rng),
                build: text(rng),
                url: HttpsUrl::new("https://conda.anaconda.org/conda-forge/linux-64/p.conda")
                    .unwrap(),
                sha256: sha256(rng),
            })
            .collect();
    }
    platform
}

/// A lock as the driver would build it: every tool freshly resolved.
fn generated(rng: &mut Rng) -> Lock {
    let mut names = BTreeSet::new();
    let mut tools = Vec::new();
    for _ in 0..rng.below(6) {
        let name = format!("tool-{}", rng.below(40));
        // One name may have several specs.
        if !names.insert(name.clone()) && rng.chance(2) {
            continue;
        }
        let kind = rng.below(6);
        let (source, requirement) = match kind {
            0 => (
                Source::Github {
                    host: None,
                    owner: Owner::new("BurntSushi").unwrap(),
                    repo: Repo::new("ripgrep").unwrap(),
                },
                rng.chance(2)
                    .then(|| VersionReq::new(VersionKind::Release, "14").unwrap()),
            ),
            1 => (
                Source::Github {
                    host: Some(GithubHost::new("ghe.corp.example").unwrap()),
                    owner: Owner::new("platform").unwrap(),
                    repo: Repo::new("cli").unwrap(),
                },
                None,
            ),
            2 => (
                Source::Conda {
                    package: PackageName::new("python").unwrap(),
                },
                rng.chance(2)
                    .then(|| VersionReq::new(VersionKind::Conda, ">=3.12,<3.14").unwrap()),
            ),
            3 => (
                Source::Git {
                    url: GitUrl::new("ssh://git@example.org/team/repo").unwrap(),
                },
                rng.chance(2)
                    .then(|| VersionReq::new(VersionKind::GitRef, "release/1.x").unwrap()),
            ),
            4 => (
                Source::Url(HttpsUrl::new("https://example.org/a@b/jq").unwrap()),
                None,
            ),
            _ => (Source::Path(RelPath::new("tools/scripts").unwrap()), None),
        };
        let mut platform = platform(rng, kind == 2);
        if kind == 1 {
            platform.asset_id = Some(rng.next() >> 1);
        }
        let version = if kind >= 4 && rng.chance(2) {
            String::new()
        } else {
            text(rng)
        };
        tools.push(LockedTool {
            name: ToolName::new(&name).unwrap(),
            source,
            requirement,
            spec: SpecDigest::new(&format!("{:016x}", rng.next())).unwrap(),
            version,
            inferred: Fact::ALL.into_iter().filter(|_| rng.chance(2)).collect(),
            trust: (kind != 5).then(|| *rng.pick(&Trust::ALL)),
            channels: if kind == 2 && rng.chance(2) {
                vec![Channel::new("conda-forge").unwrap()]
            } else {
                Vec::new()
            },
            platform,
            siblings: Vec::new(),
            raw: None,
        });
    }
    // The writer orders the tools; the caller need not.
    if rng.chance(2) {
        tools.reverse();
    }
    Lock {
        tools,
        ..Lock::default()
    }
}

// claim: LOCK-6
#[test]
fn write_is_canonical() {
    // What the writer lays out reads back as the same data, and writes the
    // same bytes again, with the blocks it read and without them.
    let mut rng = Rng::new(0x10c6);
    for _ in 0..500 {
        let lock = generated(&mut rng);
        let written = lock::write(&lock);
        let back = must_read(&written);
        assert_eq!(
            lock::write(&back),
            written,
            "write(read(write(l))) = write(l)"
        );
        let mut sorted = lock.tools.clone();
        sorted.sort_by(|a, b| (&a.name, a.spec).cmp(&(&b.name, b.spec)));
        let again = resolved_again(back);
        assert_eq!(again.tools, sorted, "the data survives:\n{written}");
        assert_eq!(lock::write(&again), written);
    }
    // The same for files: a file in the writer's layout is a fixed point,
    // and any file that reads is one after a single write.
    for (path, text) in fixtures("ok") {
        let lock = must_read(&text);
        let written = lock::write(&lock);
        assert_eq!(lock::write(&must_read(&written)), written, "{path:?}");
        assert_eq!(written, text, "{path:?} is not what the writer writes");
    }
    let canonical = fixture("every-source.lock");
    assert_eq!(
        lock::write(&resolved_again(must_read(&canonical))),
        canonical,
        "the layout is a function of the data"
    );
    // The order the tools are given in does not reach the file.
    let mut shuffled = must_read(&canonical);
    shuffled.tools.reverse();
    assert_eq!(lock::write(&shuffled), canonical);
}

#[test]
fn nothing_of_the_machine_can_enter() {
    // `write` takes the lock and nothing else: the header is constant and
    // an empty lock is the same text everywhere.
    assert_eq!(
        lock::write(&Lock::default()),
        "# gripsack.lock. Written by grip; do not edit.\nversion = 2\n"
    );
    assert_eq!(must_read(&lock::write(&Lock::default())), Lock::default());
}

// claim: LOCK-8
#[test]
fn unknown_survives() {
    let text = fixture("from-a-newer-grip.lock");
    let lock = must_read(&text);
    // It reads: what this version knows is there, what it does not is not an
    // error.
    assert_eq!(lock.tools.len(), 1);
    let ripgrep = &lock.tools[0];
    assert_eq!(ripgrep.name.as_str(), "ripgrep");
    assert_eq!(ripgrep.version, "14.1.1");
    assert_eq!(
        ripgrep.inferred,
        Fact::ALL,
        "an unknown fact is not one of ours"
    );
    assert_eq!(ripgrep.platform.strip, Some(1));
    // And writing it back keeps every unknown key and table, byte for byte.
    let written = lock::write(&lock);
    assert_eq!(written, text);
    for kept in [
        "generator = \"grip 1.3.0\"",
        "features = [\n  [\"attestations\", 2],\n  \"[[pin]]\",\n]",
        "license = \"MIT OR Unlicense\"",
        "\"attestation\"]",
        "attestation = \"\"\"\n[[pin]]\nnot a header # nor a comment\n\"\"\"",
        "[pin.darwin-arm64]",
        "[[pin.linux-x86_64.mirrors-seen]]\nat = 2026-12-04T10:00:00Z",
        "[provenance]\npolicy = \"slsa-3\"",
        "[provenance.signers]\nripgrep = [\"BurntSushi\"]",
        "[[advisory]]\nid = \"GHSA-0000\"",
    ] {
        assert!(written.contains(kept), "{kept} is lost");
    }
    assert_eq!(lock.keys.len(), 2);
    assert_eq!(lock.foreign.len(), 3);

    // A tool added beside them does not disturb them.
    let mut grown = lock.clone();
    let mut other = resolved_again(must_read(&fixture("every-source.lock")));
    grown.tools.append(&mut other.tools);
    let written = lock::write(&grown);
    let back = must_read(&written);
    assert_eq!(back.keys, lock.keys);
    assert_eq!(back.foreign, lock.foreign);
    assert_eq!(
        back.pin(&ripgrep.name, ripgrep.spec).unwrap().raw,
        ripgrep.raw
    );
}

#[test]
fn a_kept_tool_keeps_its_bytes() {
    // The RFC's example has comments and aligned values the writer would
    // never produce. Resolving one tool again rewrites that block only.
    let text = fixture("rfc-example.lock");
    let mut lock = must_read(&text);
    let block = |text: &str, name: &str| -> String {
        let start = text.find(&format!("[[pin]]\nname = \"{name}\"")).unwrap();
        let rest = &text[start..];
        let end = rest[1..].find("[[pin]]").map_or(rest.len(), |at| at + 1);
        rest[..end].trim_end().to_owned()
    };
    let nvim = lock
        .tools
        .iter_mut()
        .find(|tool| tool.name.as_str() == "nvim")
        .unwrap();
    nvim.version = "v0.11.6".to_owned();
    nvim.raw = None;
    let written = lock::write(&lock);
    for kept in ["python", "ripgrep"] {
        assert_eq!(block(&written, kept), block(&text, kept));
    }
    assert!(block(&written, "ripgrep").contains("# of the download"));
    assert!(block(&written, "nvim").contains("version = \"v0.11.6\""));
    assert_ne!(block(&written, "nvim"), block(&text, "nvim"));
    // Dropping a tool removes its block and nothing else.
    lock.tools.retain(|tool| tool.name.as_str() != "python");
    let written = lock::write(&lock);
    assert!(!written.contains("python"));
    assert_eq!(block(&written, "ripgrep"), block(&text, "ripgrep"));
}

#[test]
fn the_rfc_example_reads() {
    let lock = must_read(&fixture("rfc-example.lock"));
    let names: Vec<&str> = lock.tools.iter().map(|tool| tool.name.as_str()).collect();
    assert_eq!(names, ["nvim", "python", "ripgrep"], "sorted by name");

    let nvim = &lock.tools[0];
    assert!(
        matches!(&nvim.source, Source::Github { host: None, owner, repo }
        if owner.as_str() == "neovim" && repo.as_str() == "neovim")
    );
    assert_eq!(nvim.requirement, None);
    assert_eq!(nvim.spec.to_string(), "77e0b1a95c3d2f46");
    assert_eq!(nvim.version, "v0.11.5");
    assert_eq!(nvim.inferred, Fact::ALL);
    assert_eq!(nvim.platform.strip, Some(1));
    assert_eq!(nvim.platform.glibc, Some(Version::new("2.31").unwrap()));
    assert_eq!(nvim.platform.host_libraries, ["libgcc_s.so.1"]);
    let commands: Vec<(&str, &str)> = nvim
        .platform
        .bin
        .iter()
        .map(|(command, path)| (command.as_str(), path.as_str()))
        .collect();
    assert_eq!(commands, [("nvim", "bin/nvim")]);
    assert!(
        nvim.platform
            .url
            .as_ref()
            .unwrap()
            .as_str()
            .ends_with("nvim-linux-x86_64.tar.gz")
    );
    assert!(
        nvim.platform
            .sha256
            .unwrap()
            .to_string()
            .starts_with("9a3e")
    );
    assert!(nvim.platform.tree.unwrap().to_string().starts_with("c0de"));

    let python = &lock.tools[1];
    assert!(matches!(&python.source, Source::Conda { package } if package.as_str() == "python"));
    assert_eq!(python.requirement.as_ref().unwrap().as_str(), "3.13");
    assert_eq!(python.channels[0].as_str(), "conda-forge");
    assert_eq!(python.platform.packages.len(), 1);
    assert_eq!(python.platform.packages[0].build, "h9a34b6e_5_cp313");
    assert_eq!(python.platform.bin.len(), 2);

    let every = must_read(&fixture("every-source.lock"));
    let internal = the(&every, "internal");
    assert!(
        matches!(&internal.source, Source::Github { host: Some(host), .. }
        if host.as_str() == "ghe.corp.example")
    );
    assert_eq!(internal.platform.asset_id, Some(4711));
    let fzf = the(&every, "fzf");
    assert_eq!(fzf.version.len(), 40, "a `git:` tool is pinned by `rev`");
    assert_eq!(fzf.requirement.as_ref().unwrap().as_str(), "v0.56");
    let jq = the(&every, "jq");
    assert_eq!(jq.version, "");
}

/// Every file under `fixtures/lock/errors` is named after the one code it
/// reports, and its exact report is beside it.
#[test]
fn refusals() {
    let mut stale = Vec::new();
    let mut covered = BTreeSet::new();
    for (path, text) in fixtures("errors") {
        let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
        let report = match read(&text) {
            Err(report) => report,
            Ok(_) => panic!("{name}.lock reads"),
        };
        well_formed(&text, &report);
        for diagnostic in report.diagnostics() {
            assert!(
                name.starts_with(&diagnostic.code.to_string()),
                "{name}.lock reports {} as well",
                diagnostic.code
            );
            assert!(diagnostic.primary.is_some(), "{name}.lock: no span");
            assert!(diagnostic.help.is_some(), "{name}.lock: no help line");
            covered.insert(diagnostic.code);
        }
        let rendered = support::render(&text, &report);
        let expected = path.with_extension("expected");
        if std::env::var_os("BLESS").is_some() {
            std::fs::write(&expected, &rendered).unwrap();
        } else if std::fs::read_to_string(&expected).ok().as_deref() != Some(rendered.as_str()) {
            stale.push(format!("{}:\n{rendered}", expected.display()));
        }
    }
    assert!(
        stale.is_empty(),
        "reports differ from the fixtures:\n{}",
        stale.join("\n")
    );
    let reader: BTreeSet<Code> = Code::LOCK_READER.iter().copied().collect();
    assert_eq!(
        covered, reader,
        "every code of the lock reader has a fixture"
    );
}

#[test]
fn another_version_is_one_message() {
    // Nothing below the version is looked at: the blocks of a later format
    // are not this reader's to judge.
    let text = "version = 3\n\n[[pin]]\nname = 7\n";
    let report = read(text).unwrap_err();
    let codes: Vec<Code> = report.diagnostics().iter().map(|d| d.code).collect();
    assert_eq!(codes, [Code::Lock(LockCode::UnsupportedLockVersion)]);
    assert_eq!(
        support::covered(text, report.diagnostics()[0].primary.unwrap()),
        "3"
    );

    let report = read("version = 2\npin = [\n").unwrap_err();
    assert_eq!(
        report.diagnostics()[0].code,
        Code::File(FileCode::TomlSyntax)
    );
}

fn manifest(text: &str) -> gripsack_manifest::model::Manifest {
    support::must_read(text)
}

/// The declarations of `manifest`, one row for each pin the lock needs.
fn declared(manifest: &gripsack_manifest::model::Manifest) -> Vec<(String, SpecDigest)> {
    lock::declared(manifest)
        .into_iter()
        .map(|(name, spec)| (name.to_string(), spec))
        .collect()
}

#[test]
fn a_pin_answers_a_name_with_a_spec() {
    const FILE: &str = r#"
[tools]
ripgrep = "github:BurntSushi/ripgrep@14"
fd = "github:sharkdp/fd"

[environments.cpp.tools]
cmake = "conda:cmake"
"#;
    let before = declared(&manifest(FILE));
    let names: Vec<&str> = before.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["cmake", "fd", "ripgrep"]);

    // Whitespace, comments, key order and the table form change nothing.
    let respelled = manifest(
        r#"
[environments.cpp.tools]
cmake = { conda = "cmake" }   # the same tool

[tools]
fd      = "github:sharkdp/fd"
ripgrep = { version = "14", github = "BurntSushi/ripgrep" }
"#,
    );
    assert_eq!(declared(&respelled), before);

    // One changed line changes exactly that tool's spec.
    let changed = declared(&manifest(&FILE.replace("ripgrep@14", "ripgrep@15")));
    assert_eq!(changed[..2], before[..2]);
    assert_eq!(changed[2].0, "ripgrep");
    assert_ne!(changed[2].1, before[2].1);

    // A tool moved to another environment is the same tool (D-0020), and so
    // is one that two environments declare alike.
    let moved = r#"
[tools]
ripgrep = "github:BurntSushi/ripgrep@14"

[environments.cpp.tools]
cmake = "conda:cmake"
fd = "github:sharkdp/fd"
"#;
    assert_eq!(declared(&manifest(moved)), before);
    let twice = format!("{moved}\n[environments.py.tools]\nfd = \"github:sharkdp/fd\"\n");
    assert_eq!(declared(&manifest(&twice)), before);
}

// claim: LOCK-26
#[test]
fn two_versions_of_one_tool_have_two_pins() {
    let m = manifest(
        r#"
[environments.py311.tools]
python = "conda:python@3.11"

[environments.py312.tools]
python = "conda:python@3.12"
"#,
    );
    let pairs = declared(&m);
    assert_eq!(pairs.len(), 2);
    assert_eq!(
        (pairs[0].0.as_str(), pairs[1].0.as_str()),
        ("python", "python")
    );
    let mut lock = resolved_again(must_read(&fixture("rfc-example.lock")));
    lock.tools.retain(|tool| tool.name.as_str() == "python");
    let mut second = lock.tools[0].clone();
    lock.tools[0].spec = pairs[0].1;
    second.spec = pairs[1].1;
    second.version = "3.12.8".to_owned();
    lock.tools.push(second);
    let back = must_read(&lock::write(&lock));
    let python = ToolName::new("python").unwrap();
    let of = |spec| back.pin(&python, spec).unwrap().version.clone();
    assert_ne!(of(pairs[0].1), of(pairs[1].1));

    // The same name with the same spec twice is refused.
    lock.tools[1].spec = pairs[0].1;
    assert!(read(&lock::write(&lock)).is_err());
}

// claim: LOCK-30
#[test]
fn siblings_survive() {
    // The tables of another platform, scattered and with comments of their
    // own, stay byte for byte when the pin is resolved again.
    const OTHER: &str = "[pin.linux-aarch64]\nversion = \"14.1.1\"   # by another grip\nshape = { of = [\"things\"] }";
    const PARTS: &str =
        "[[pin.linux-aarch64.part]]\npath = \"x\"\n\n[[pin.linux-aarch64.part]]\npath = \"y\"";
    const THIRD: &str = "[pin.darwin-arm64]\nurl = \"https://example.org/rg\"";
    let canonical = lock::write(&resolved_again({
        let mut lock = must_read(&fixture("rfc-example.lock"));
        lock.tools.retain(|tool| tool.name.as_str() == "ripgrep");
        lock
    }));
    let own = canonical.find("[pin.linux-x86_64]").unwrap();
    let text = format!(
        "{}{OTHER}\n\n{}\n{THIRD}\n\n{PARTS}\n",
        &canonical[..own],
        &canonical[own..]
    );
    let lock = must_read(&text);
    assert_eq!(lock::write(&lock), text, "kept as written");
    let platforms: Vec<&str> = lock.tools[0]
        .siblings
        .iter()
        .map(|sibling| sibling.platform.as_str())
        .collect();
    assert_eq!(platforms, ["linux-aarch64", "darwin-arm64"]);
    let mut moved = resolved_again(lock);
    moved.tools[0].version = "14.2.0".to_owned();
    let written = lock::write(&moved);
    assert_eq!(
        written,
        format!(
            "{}\n{OTHER}\n\n{PARTS}\n\n{THIRD}\n",
            canonical.replace("version = \"14.1.1\"", "version = \"14.2.0\"")
        )
    );
    assert_eq!(lock::write(&must_read(&written)), written);
    assert_eq!(resolved_again(must_read(&written)).tools, moved.tools);
}

// claim: LOCK-29
#[test]
fn version_1_reads_and_is_written_as_version_2() {
    for (path, text) in fixtures("v1") {
        let old = must_read(&text);
        assert!(old.outdated, "{path:?}");
        let written = lock::write(&old);
        let name = path.file_name().unwrap().to_str().unwrap();
        let new = resolved_again(must_read(&fixture(name)));
        assert!(!new.outdated);
        assert_eq!(
            resolved_again(old).tools,
            new.tools,
            "{name}: every pin stays"
        );
        assert_eq!(written, lock::write(&new), "{name}");
    }
}

fn well_formed(text: &str, report: &Report) {
    assert!(!report.diagnostics().is_empty());
    for diagnostic in report.diagnostics() {
        assert!(!diagnostic.message.is_empty());
        let spans = diagnostic
            .primary
            .iter()
            .chain(diagnostic.labels.iter().map(|(span, _)| span));
        for span in spans {
            assert!(span.start <= span.end && span.end as usize <= text.len());
            assert!(
                text.is_char_boundary(span.start as usize)
                    && text.is_char_boundary(span.end as usize)
            );
        }
    }
}

/// `read` returns on every input, and whatever it accepts the writer gives
/// back as a file that reads as the same lock.
fn total(text: &str) {
    match read(text) {
        Err(report) => well_formed(text, &report),
        Ok(lock) => {
            let written = lock::write(&lock);
            let back = read(&written).unwrap_or_else(|report| {
                panic!(
                    "{text:?} reads and is written as\n{written}\nwhich does not:\n{}",
                    support::render(&written, &report)
                )
            });
            assert_eq!(lock::write(&back), written, "from {text:?}");
            assert_eq!(resolved_again(back).tools, resolved_again(lock).tools);
        }
    }
}

#[test]
fn arbitrary_text_reads_or_is_refused() {
    let corpus: Vec<String> = fixtures("ok")
        .into_iter()
        .chain(fixtures("errors"))
        .map(|(_, text)| text)
        .collect();
    const SPLICES: [&str; 22] = [
        "[[pin]]\n",
        "[pin.linux-x86_64]\n",
        "[pin]\n",
        "[other]\n",
        "[[other]]\n",
        "\"\"\"",
        "'''",
        "\"",
        "'",
        "#",
        "\n",
        "\r\n",
        "[",
        "]",
        "{",
        "}",
        "\\",
        "version = 2\n",
        "pin = []\n",
        "x = [\n[1],\n]\n",
        " ",
        "é",
    ];
    let mut rng = Rng::new(0x70c4);
    for text in &corpus {
        total(text);
        for _ in 0..400 {
            let mut mutated = text.clone();
            for _ in 0..rng.below(3) + 1 {
                let mut at = rng.below(mutated.len() + 1);
                while !mutated.is_char_boundary(at) {
                    at -= 1;
                }
                match rng.below(3) {
                    0 => mutated.insert_str(at, rng.pick(&SPLICES)),
                    1 => mutated.truncate(at),
                    _ => {
                        let mut end = (at + rng.below(40)).min(mutated.len());
                        while !mutated.is_char_boundary(end) {
                            end -= 1;
                        }
                        mutated.replace_range(at..end.max(at), "");
                    }
                }
            }
            total(&mutated);
        }
    }
    for _ in 0..2000 {
        let noise: String = (0..rng.below(12)).map(|_| *rng.pick(&SPLICES)).collect();
        total(&noise);
    }
}

// claim: LOCK-21
#[test]
fn parts_round_trip() {
    // The writer's own layout is a fixed point, and a tool made of parts
    // reads back with its source rebuilt from its parts.
    let canonical = fixture("url-parts.lock");
    let lock = must_read(&canonical);
    let [tool] = lock.tools.as_slice() else {
        panic!("{lock:#?}")
    };
    let Source::UrlParts(parts) = &tool.source else {
        panic!("{:?}", tool.source)
    };
    let pairs: Vec<(&str, &str)> = parts
        .iter()
        .map(|(path, url)| (path.as_str(), url.as_str()))
        .collect();
    assert_eq!(
        pairs,
        [
            (
                "cetz/0.3.4",
                "https://packages.typst.org/preview/cetz-0.3.4.tar.gz"
            ),
            (
                "tablex/0.0.9",
                "https://packages.typst.org/preview/tablex-0.0.9.tar.gz"
            ),
        ]
    );
    assert_eq!(tool.platform.parts.len(), 2);
    assert_eq!(lock::write(&resolved_again(lock.clone())), canonical);
    assert_eq!(lock::write(&must_read(&lock::write(&lock))), canonical);
    // Parts in another order, as a fetch may finish them: the same bytes.
    let mut shuffled = resolved_again(lock);
    shuffled.tools[0].platform.parts.reverse();
    assert_eq!(lock::write(&shuffled), canonical);
    let swapped = {
        let (head, parts) =
            canonical.split_at(canonical.find("\n[[pin.linux-x86_64.part]]").unwrap());
        let mut blocks: Vec<&str> = parts.split_inclusive("strip = 0\n").collect();
        blocks.reverse();
        format!("{head}{}", blocks.concat())
    };
    assert_ne!(swapped, canonical);
    assert_eq!(lock::write(&resolved_again(must_read(&swapped))), canonical);

    // What a tool made of parts cannot do without is `E0202`.
    let without = |key: &str| {
        canonical
            .lines()
            .filter(|line| !line.starts_with(&format!("{key} =")))
            .map(|line| format!("{line}\n"))
            .collect::<String>()
    };
    for key in ["tree", "bin", "path", "url", "sha256", "strip"] {
        let report = read(&without(key)).unwrap_err();
        assert!(
            report
                .diagnostics()
                .iter()
                .all(|diagnostic| diagnostic.code == Code::Lock(LockCode::IncompleteLockEntry)),
            "{key}: {report:?}"
        );
    }
    let no_parts: String = canonical
        .split("\n[[pin.linux-x86_64.part]]")
        .next()
        .unwrap()
        .to_owned();
    let report = read(&format!("{no_parts}\n")).unwrap_err();
    assert_eq!(
        report.diagnostics()[0].code,
        Code::Lock(LockCode::IncompleteLockEntry)
    );
    // Part paths that clash, case ignored, are a block that cannot be used.
    let clash = canonical.replace("path = \"tablex/0.0.9\"", "path = \"CETZ/0.3.4/x\"");
    let report = read(&clash).unwrap_err();
    assert_eq!(
        report.diagnostics()[0].code,
        Code::Lock(LockCode::IncompleteLockEntry)
    );
}

// claim: LOCK-24
#[test]
fn launch_round_trip() {
    let canonical = fixture("launchers.lock");
    let lock = must_read(&canonical);
    let server = the(&lock, "server");
    assert!(server.platform.bin.is_empty());
    assert_eq!(server.platform.launch.len(), 2);
    let tsserver = server
        .platform
        .launch
        .get(&CommandName::new("tsserver").unwrap())
        .unwrap();
    assert_eq!(
        *tsserver,
        LockedLaunch {
            program: LockedLaunchProgram {
                tool: ToolName::new("runtime").unwrap(),
                path: RelPath::new("bin/node").unwrap(),
            },
            args: vec![
                LockedLaunchArg::Literal("--max-old-space-size=4096".to_owned()),
                LockedLaunchArg::Path {
                    tool: ToolName::new("server").unwrap(),
                    path: RelPath::new("lib/tsserver.js").unwrap(),
                    prefix: None,
                },
                LockedLaunchArg::Home {
                    path: RelPath::new(".cache/tsserver").unwrap(),
                    prefix: Some("--log-dir=".to_owned()),
                },
            ],
        }
    );

    // Canonical writer round-trip: re-writing resolved blocks produces the
    // exact same bytes, and reading again yields the same data.
    assert_eq!(lock::write(&resolved_again(lock.clone())), canonical);
    assert_eq!(lock::write(&must_read(&lock::write(&lock))), canonical);

    // Empty prefix in input is canonicalized away when written back.
    let with_empty_prefix = canonical.replace(
        r#"{ tool = "server", path = "lib/tsserver.js" }"#,
        r#"{ tool = "server", path = "lib/tsserver.js", prefix = "" }"#,
    );
    assert_eq!(
        lock::write(&resolved_again(must_read(&with_empty_prefix))),
        canonical
    );

    // Collision between `bin` and `launch` inside one tool block is `E0215`.
    let bin_clash = canonical.replace("bin = {}", r#"bin = { tsserver = "bin/tsserver" }"#);
    let report = read(&bin_clash).unwrap_err();
    assert!(
        report
            .diagnostics()
            .iter()
            .any(|d| d.code == Code::Lock(LockCode::CommandClash)),
        "expected E0215 on bin/launch clash: {report:?}"
    );

    // Malformed launcher entries in the lock are `E0202`.
    for bad in [
        // Empty run array
        canonical.replace(
            r#"checker = [{ tool = "runtime", path = "bin/node" }, { tool = "server", path = "cli.mjs" }]"#,
            "checker = []",
        ),
        // Program missing `tool`
        canonical.replace(
            r#"checker = [{ tool = "runtime", path = "bin/node" }, { tool = "server", path = "cli.mjs" }]"#,
            r#"checker = [{ path = "bin/node" }]"#,
        ),
        // Program as string
        canonical.replace(
            r#"checker = [{ tool = "runtime", path = "bin/node" }, { tool = "server", path = "cli.mjs" }]"#,
            r#"checker = ["bin/node"]"#,
        ),
        // Arg mixing `home` and `tool`
        canonical.replace(
            r#"checker = [{ tool = "runtime", path = "bin/node" }, { tool = "server", path = "cli.mjs" }]"#,
            r#"checker = [{ tool = "runtime", path = "bin/node" }, { home = "a", tool = "server" }]"#,
        ),
        // Unknown key in arg
        canonical.replace(
            r#"checker = [{ tool = "runtime", path = "bin/node" }, { tool = "server", path = "cli.mjs" }]"#,
            r#"checker = [{ tool = "runtime", path = "bin/node" }, { home = "a", extra = "b" }]"#,
        ),
    ] {
        let report = read(&bad).unwrap_err();
        assert!(
            report
                .diagnostics()
                .iter()
                .all(|d| d.code == Code::Lock(LockCode::IncompleteLockEntry)),
            "expected E0202: {report:?}"
        );
    }
}
