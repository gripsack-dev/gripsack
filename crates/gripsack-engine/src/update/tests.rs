//! Spec: docs/spec/cli.md

use super::release::{archive, expected_digest};
use super::*;
use crate::port::{FsRead, MemClock, MemFs, MemLocks, MemNet, MemSpawn, Status};
use sha2::{Digest, Sha256};
use std::io::Write;

fn version(text: &str) -> Version {
    Version::parse(text).unwrap()
}

#[test]
fn pre_releases_parse_and_sort_before_their_release() {
    let dev = version("1.0.0-dev");
    let release = version("1.0.0");
    assert!(dev < release);
    assert!(version("0.6.9") < dev);
    assert!(release < version("1.1.0-rc.1"));
    assert_eq!(version("v1.0.0"), release);
    for bad in [
        "1.0.0-",
        "1.0.0-de v",
        "1.0.0-dev/x",
        "1.0",
        "1.0.0.1",
        "01.0.0",
        "1.0.0-rc.01",
        "+1.0.0",
        "1.0.0-rc..1",
    ] {
        assert!(Version::parse(bad).is_none(), "{bad:?}");
    }
}

#[test]
fn pre_release_identifiers_sort_by_semver_rules() {
    // Numeric identifiers compare as numbers, so rc.10 is after rc.2.
    assert!(version("1.0.0-rc.2") < version("1.0.0-rc.10"));
    assert!(version("1.0.0-rc.9") < version("1.0.0-rc.10"));
    // semver 2.0.0, 11: the example chain, in order.
    let chain = [
        "1.0.0-alpha",
        "1.0.0-alpha.1",
        "1.0.0-alpha.beta",
        "1.0.0-beta",
        "1.0.0-beta.2",
        "1.0.0-beta.11",
        "1.0.0-rc.1",
        "1.0.0",
    ]
    .map(version);
    for pair in chain.windows(2) {
        assert!(pair[0] < pair[1], "{} < {}", pair[0], pair[1]);
    }
}

#[test]
fn requested_versions_cannot_be_paths_refs_or_noncanonical_aliases() {
    for invalid in [
        "../0.47.0",
        "v0.47.0",
        "00.47.0",
        "0.47.0\n",
        "0.47",
        "0.47.0.1",
    ] {
        assert!(requested(invalid).is_err(), "{invalid:?}");
    }
    // A pre-release is installed only when it is named.
    assert_eq!(requested("1.0.0-rc.2").unwrap(), version("1.0.0-rc.2"));
}

fn request(named: Option<&str>, reinstall: bool) -> Request {
    Request {
        check: false,
        reinstall,
        version: named.map(version),
    }
}

#[test]
fn same_version_replacement_requires_explicit_reinstall() {
    let same = version("0.47.0");
    assert!(!should_replace(&request(None, false), &same, &same).unwrap());
    assert!(should_replace(&request(Some("0.47.0"), true), &same, &same).unwrap());
    assert!(should_replace(&request(None, false), &version("0.48.0"), &same).unwrap());
}

#[test]
fn explicit_old_reader_is_never_a_reinstall() {
    let current = version("0.47.0");
    let older = version("0.46.0");
    for reinstall in [false, true] {
        assert!(should_replace(&request(Some("0.46.0"), reinstall), &older, &current).is_err());
    }
    assert!(!should_replace(&request(None, false), &older, &current).unwrap());
}

#[test]
fn sidecar_must_name_the_tarball_with_a_full_digest() {
    let digest = "a".repeat(64);
    assert_eq!(
        expected_digest(&format!("{digest}  x.tar.gz\n"), "x.tar.gz").unwrap(),
        digest
    );
    assert!(expected_digest(&format!("{digest}  y.tar.gz\n"), "x.tar.gz").is_err());
    assert!(expected_digest("abc  x.tar.gz\n", "x.tar.gz").is_err());
    assert!(expected_digest(&digest, "x.tar.gz").is_err());
}

#[test]
fn the_version_answer_is_one_grip_line() {
    assert_eq!(reported(b"grip 0.37.0\n"), Some(version("0.37.0")));
    assert!(reported(b"grip 0.37.0\nextra\n").is_none());
    assert!(reported(b"other 0.37.0\n").is_none());
    assert!(reported(b"grip 0.37.0 x\n").is_none());
}

fn latest_answer(tag: &str, prerelease: bool) -> Vec<u8> {
    format!(r#"{{"tag_name": "{tag}", "prerelease": {prerelease}, "draft": false}}"#).into_bytes()
}

#[test]
fn the_latest_release_is_the_apis_and_carries_the_token() {
    let net = MemNet::new()
        .token("https://api.github.com/")
        .serve(LATEST, latest_answer("core-v1.2.0", false));
    let clock = MemClock::new();
    assert_eq!(resolve(&net, &clock, TIME, None).unwrap(), version("1.2.0"));
    assert_eq!(net.authorized(), [(LATEST.to_owned(), 0)]);

    let net = MemNet::new().serve(LATEST, latest_answer("core-v1.3.0-rc.1", true));
    let refused = resolve(&net, &clock, TIME, None).unwrap_err();
    assert!(refused.contains("pre-release"), "{refused}");
}

#[test]
fn a_named_release_must_be_published() {
    let named = version("99.99.99");
    let net = MemNet::new();
    let clock = MemClock::new();
    let refused = resolve(&net, &clock, TIME, Some(&named)).unwrap_err();
    assert!(refused.contains("not found"), "{refused}");
    let net = MemNet::new().status(&format!("{}.sha256", asset(&named)), 503);
    let refused = resolve(&net, &clock, TIME, Some(&named)).unwrap_err();
    assert!(refused.contains("cannot confirm"), "{refused}");
}

/// A release archive of `version` whose `grip` is `program`, and its sidecar.
fn release(net: MemNet, version: &Version, program: &[u8], corrupt: bool) -> MemNet {
    let mut tar = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(program.len() as u64);
    header.set_mode(0o755);
    header.set_cksum();
    tar.append_data(
        &mut header,
        format!("gripsack-{version}-{TARGET}/grip"),
        program,
    )
    .unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&tar.into_inner().unwrap()).unwrap();
    let bytes = gz.finish().unwrap();
    let digest = if corrupt {
        "0".repeat(64)
    } else {
        hex::encode(Sha256::digest(&bytes))
    };
    let url = asset(version);
    net.serve(
        &format!("{url}.sha256"),
        format!("{digest}  {}\n", archive(version)),
    )
    .serve(&url, bytes)
}

/// `/opt/bin/grip` holding `bytes`, and the directory.
fn installation(fs: &MemFs, bytes: &[u8]) -> crate::port::MemDir {
    let root = fs.root().unwrap();
    let mode = Permissions::new(0o755);
    fs.create_dir(&root, &Name::new("opt").unwrap(), mode)
        .unwrap();
    let opt = fs.open_dir(&root, &Name::new("opt").unwrap()).unwrap();
    fs.create_dir(&opt, &Name::new("bin").unwrap(), mode)
        .unwrap();
    let bin = fs.open_dir(&opt, &Name::new("bin").unwrap()).unwrap();
    let mut file = fs
        .create_file(&bin, &Name::new("grip").unwrap(), mode)
        .unwrap();
    fs.write(&mut file, bytes).unwrap();
    bin
}

/// A spawn where the installed binary is `installed` and the staged one
/// reports `staged`.
fn binaries(installed: &'static str, staged: &'static str) -> MemSpawn {
    let answer = |text: &'static str| {
        move |_: &Launch| Status {
            code: Some(0),
            stdout: format!("grip {text}\n").into_bytes(),
            stderr: Vec::new(),
        }
    };
    MemSpawn::new()
        .program("/opt/bin/grip", answer(installed))
        .program("/opt/bin/.grip.self-update", answer(staged))
}

fn update(fs: &MemFs, net: &MemNet, spawn: &MemSpawn, request: &Request) -> Result<Answer, String> {
    let clock = MemClock::new();
    let ports = Ports {
        fs,
        net,
        spawn,
        clock: &clock,
    };
    self_update(
        &ports,
        |_| MemLocks::new(),
        Path::new("/opt/bin/grip"),
        &version("1.0.0"),
        request,
    )
}

fn names(fs: &MemFs, dir: &crate::port::MemDir) -> Vec<String> {
    fs.read_dir(dir)
        .unwrap()
        .iter()
        .map(|name| name.as_os_str().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn a_verified_release_replaces_the_installed_binary() {
    let fs = MemFs::new();
    let bin = installation(&fs, b"old");
    let next = version("1.1.0");
    let net = release(
        MemNet::new().serve(LATEST, latest_answer("core-v1.1.0", false)),
        &next,
        b"new",
        false,
    );
    let spawn = binaries("1.0.0", "1.1.0");
    let answer = update(&fs, &net, &spawn, &request(None, false)).unwrap();
    assert!(
        answer.line.starts_with("updated 1.0.0 → 1.1.0"),
        "{answer:?}"
    );
    assert_eq!(fs.read(&bin, &Name::new("grip").unwrap()).unwrap(), b"new");
    let grip = fs.metadata(&bin, &Name::new("grip").unwrap()).unwrap();
    assert_eq!(grip.permissions, Permissions::new(0o755));
    // Nothing is left beside it (the lock's file is the adapter's).
    assert_eq!(names(&fs, &bin), ["grip"]);
    // The archive is asked for as bytes; nothing carried a token.
    assert_eq!(net.asked_for_bytes(), [asset(&next)]);
    assert!(net.authorized().is_empty());
}

#[test]
fn a_checksum_mismatch_keeps_the_installed_binary() {
    let fs = MemFs::new();
    let bin = installation(&fs, b"old");
    let net = release(
        MemNet::new().serve(LATEST, latest_answer("core-v1.1.0", false)),
        &version("1.1.0"),
        b"new",
        true,
    );
    let spawn = binaries("1.0.0", "1.1.0");
    let refused = update(&fs, &net, &spawn, &request(None, false)).unwrap_err();
    assert!(refused.contains("checksum mismatch"), "{refused}");
    assert_eq!(fs.read(&bin, &Name::new("grip").unwrap()).unwrap(), b"old");
    assert!(
        !names(&fs, &bin)
            .iter()
            .any(|name| name.ends_with(".self-update"))
    );
}

#[test]
fn a_binary_that_reports_another_version_is_not_installed() {
    let fs = MemFs::new();
    let bin = installation(&fs, b"old");
    let net = release(
        MemNet::new().serve(LATEST, latest_answer("core-v1.1.0", false)),
        &version("1.1.0"),
        b"new",
        false,
    );
    let spawn = binaries("1.0.0", "1.2.0");
    let refused = update(&fs, &net, &spawn, &request(None, false)).unwrap_err();
    assert!(refused.contains("reports 1.2.0"), "{refused}");
    assert_eq!(fs.read(&bin, &Name::new("grip").unwrap()).unwrap(), b"old");
}

#[test]
fn check_and_the_current_release_download_nothing() {
    let fs = MemFs::new();
    let bin = installation(&fs, b"old");
    let net = release(
        MemNet::new().serve(LATEST, latest_answer("core-v1.1.0", false)),
        &version("1.1.0"),
        b"new",
        false,
    );
    let spawn = binaries("1.1.0", "1.1.0");
    let check = Request {
        check: true,
        ..request(None, false)
    };
    let answer = update(&fs, &net, &spawn, &check).unwrap();
    assert!(
        answer.newer && answer.line.contains("1.1.0 available"),
        "{answer:?}"
    );
    // The installed binary already is 1.1.0, whatever this build is.
    let answer = update(&fs, &net, &spawn, &request(None, false)).unwrap();
    assert_eq!(answer.line, "grip 1.1.0 is current");
    assert!(net.asked_for_bytes().is_empty());
    assert_eq!(fs.read(&bin, &Name::new("grip").unwrap()).unwrap(), b"old");
}

#[test]
fn an_older_named_release_is_refused() {
    let fs = MemFs::new();
    installation(&fs, b"old");
    let older = version("0.9.0");
    let net = release(MemNet::new(), &older, b"older", false);
    let spawn = binaries("1.0.0", "0.9.0");
    let refused = update(&fs, &net, &spawn, &request(Some("0.9.0"), false)).unwrap_err();
    assert!(refused.contains("does not downgrade"), "{refused}");
    assert!(net.asked_for_bytes().is_empty());
}

#[test]
fn a_link_is_followed_and_its_target_replaced() {
    let fs = MemFs::new();
    installation(&fs, b"old");
    let root = fs.root().unwrap();
    let opt = fs.open_dir(&root, &Name::new("opt").unwrap()).unwrap();
    fs.symlink(&opt, &Name::new("grip").unwrap(), Path::new("bin/grip"))
        .unwrap();
    let found = Installed::find(&fs, Path::new("/opt/grip")).unwrap();
    assert_eq!(found.path(), Path::new("/opt/bin/grip"));
    // Linux names a replaced binary `PATH (deleted)`.
    let found = Installed::find(&fs, Path::new("/opt/bin/grip (deleted)")).unwrap();
    assert_eq!(found.path(), Path::new("/opt/bin/grip"));
}

#[test]
fn a_moved_directory_is_not_written_through() {
    let fs = MemFs::new();
    installation(&fs, b"old");
    let found = Installed::find(&fs, Path::new("/opt/bin/grip")).unwrap();
    assert!(found.snapshot(&fs).is_ok());
    let root = fs.root().unwrap();
    let opt = fs.open_dir(&root, &Name::new("opt").unwrap()).unwrap();
    fs.rename(
        &opt,
        &Name::new("bin").unwrap(),
        &opt,
        &Name::new("moved").unwrap(),
    )
    .unwrap();
    installation_at(&fs, &opt);
    let refused = found.snapshot(&fs).unwrap_err();
    assert!(refused.to_string().contains("parent changed"), "{refused}");
}

/// Another `bin/grip` in `opt`.
fn installation_at(fs: &MemFs, opt: &crate::port::MemDir) {
    let mode = Permissions::new(0o755);
    fs.create_dir(opt, &Name::new("bin").unwrap(), mode)
        .unwrap();
    let bin = fs.open_dir(opt, &Name::new("bin").unwrap()).unwrap();
    let mut file = fs
        .create_file(&bin, &Name::new("grip").unwrap(), mode)
        .unwrap();
    fs.write(&mut file, b"unrelated").unwrap();
}
