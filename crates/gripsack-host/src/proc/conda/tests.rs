//! Spec: docs/spec/store.md
//!
//! The engine's helper driver over the real adapter: a request frame
//! crosses a supervised process's standard input and its response frame
//! comes back, with a shell script standing where the helper goes.
use super::*;
use gripsack_engine::fetch::conda::helper::{Helper, HelperError, Solve};
use gripsack_engine::fetch::conda::protocol::{Request, Response, SolvedPackage, SolvedResponse};
use gripsack_engine::port::NetSettings;
use std::time::Duration;
use std::{fs, os::unix::fs::PermissionsExt};

struct Fixture {
    directory: tempfile::TempDir,
    spawn: HelperSpawn,
}

fn package() -> SolvedPackage {
    SolvedPackage {
        name: "jq".into(),
        version: "1.7".to_owned().try_into().unwrap(),
        build: "h0_0".into(),
        subdir: "linux-64".into(),
        file_name: "jq-1.7-h0_0.conda".into(),
        sha256: "ab".repeat(32),
        size: 2,
        channel: 0,
    }
}

fn solved(attempt: u64) -> Vec<u8> {
    protocol::encode_response(&Response::Solved(SolvedResponse {
        attempt,
        packages: vec![package()],
    }))
    .unwrap()
}

impl Fixture {
    /// A helper that keeps its request and its environment, prints
    /// `response` and then runs `ending`.
    fn new(response: &[u8], ending: &str, expected: Option<Sha256Digest>) -> io::Result<Self> {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("response"), response).unwrap();
        let path = directory.path().join("helper");
        let script = format!(
            "#!/bin/sh\nset -eu\n/usr/bin/env > environment\ncat > request\ncat response\n{ending}\n"
        );
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let limits = Limits {
            timeout: Duration::from_secs(20),
            ..Limits::default()
        };
        let deadline = Instant::now() + Duration::from_secs(20);
        let spawn = HelperSpawn::select(
            &crate::authority::authority().processes(),
            &path,
            expected,
            limits,
            deadline,
        )?;
        Ok(Self { directory, spawn })
    }

    fn solve(&self, network: &NetSettings) -> Result<Vec<SolvedPackage>, HelperError> {
        let solve = Solve {
            channels: vec!["https://conda.anaconda.org/conda-forge".into()],
            specs: vec!["jq".into()],
            virtual_packages: Vec::new(),
        };
        Helper::new(&self.spawn, self.spawn.path(), network).solve(
            41,
            &solve,
            self.directory.path(),
        )
    }

    fn kept(&self, name: &str) -> Vec<u8> {
        fs::read(self.directory.path().join(name)).unwrap()
    }
}

#[test]
fn a_request_frame_goes_in_and_a_response_frame_comes_out() {
    let fixture = Fixture::new(&solved(41), "exit 0", None).unwrap();
    assert_eq!(fixture.solve(&NetSettings::default()).unwrap(), [package()]);
    let Request::Solve(request) = protocol::decode_request(&fixture.kept("request")).unwrap()
    else {
        panic!("not a solve");
    };
    assert_eq!(request.attempt, 41);
    assert_eq!(request.specs, ["jq"]);
}

// claim: NET-2
#[test]
fn the_helper_inherits_nothing_and_gets_no_token() {
    let fixture = Fixture::new(&solved(41), "exit 0", None).unwrap();
    // What the engine hands over is only what `NetSettings` keeps; a
    // variable that is not one of the boundary's is dropped here as well.
    let network = NetSettings::new(
        [
            ("HTTPS_PROXY", "http://proxy.corp.example:3128"),
            ("HTTP_PROXY", "http://proxy.corp.example:3128"),
            ("SSL_CERT_FILE", "/etc/corp/ca.pem"),
            ("GH_TOKEN", "canary"),
        ]
        .map(|(name, value)| (name.into(), value.into())),
    );
    fixture.solve(&network).unwrap();
    let environment = String::from_utf8(fixture.kept("environment")).unwrap();
    let mut names: Vec<&str> = environment
        .lines()
        .filter_map(|line| line.split_once('=').map(|(name, _)| name))
        // What `sh` sets for itself.
        .filter(|name| !matches!(*name, "PWD" | "SHLVL" | "_" | "OLDPWD"))
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["HTTPS_PROXY", "SSL_CERT_FILE"]);
    assert!(!environment.contains("canary"));

    let direct = Launch {
        program: fixture.spawn.path().into(),
        args: Vec::new(),
        env: [
            ("GH_TOKEN", "canary"),
            ("HTTP_PROXY", "http://p"),
            ("LD_PRELOAD", "/x.so"),
        ]
        .map(|(name, value)| (name.into(), value.into()))
        .to_vec(),
        unset: Vec::new(),
        dir: fixture.directory.path().to_owned(),
        input: Vec::new(),
    };
    fixture.spawn.run(&direct).unwrap();
    let environment = String::from_utf8(fixture.kept("environment")).unwrap();
    for name in ["GH_TOKEN", "HTTP_PROXY", "LD_PRELOAD", "canary"] {
        assert!(!environment.contains(name), "{name}");
    }
}

#[test]
fn only_bytes_with_the_pinned_digest_are_selected() {
    let other = Sha256Digest::of(b"another helper");
    let error = Fixture::new(&solved(41), "exit 0", Some(other))
        .err()
        .unwrap();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    // The release's pin is a digest, and the fixture is not that helper.
    let error = Fixture::new(&solved(41), "exit 0", Some(pinned().unwrap()))
        .err()
        .unwrap();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
}

#[test]
fn the_selected_bytes_run_even_when_the_file_changes_afterwards() {
    let fixture = Fixture::new(&solved(41), "exit 0", None).unwrap();
    fs::write(
        fixture.directory.path().join("helper"),
        "#!/bin/sh\nexit 7\n",
    )
    .unwrap();
    assert_eq!(fixture.solve(&NetSettings::default()).unwrap(), [package()]);
}

#[test]
fn a_success_frame_does_not_survive_a_failing_exit_or_a_stale_attempt() {
    let failing = Fixture::new(&solved(41), "exit 3", None).unwrap();
    let error = failing.solve(&NetSettings::default()).unwrap_err();
    assert!(
        matches!(error, HelperError::Ended { code: Some(3), .. }),
        "{error}"
    );
    let stale = Fixture::new(&solved(40), "exit 0", None).unwrap();
    assert!(matches!(
        stale.solve(&NetSettings::default()),
        Err(HelperError::Attempt { sent: 41, got: 40 })
    ));
}

#[test]
fn another_program_an_exec_and_an_oversized_answer_are_refused() {
    let fixture = Fixture::new(&solved(41), "exit 0", None).unwrap();
    let launch = |program: &Path| Launch {
        program: program.into(),
        args: Vec::new(),
        env: Vec::new(),
        unset: Vec::new(),
        dir: fixture.directory.path().to_owned(),
        input: Vec::new(),
    };
    let error = fixture
        .spawn
        .run(&launch(Path::new("/bin/sh")))
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    let error = fixture
        .spawn
        .exec(&launch(fixture.spawn.path()))
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);

    let flood = "head -c 40000000 /dev/zero";
    let flooding = Fixture::new(b"", flood, None).unwrap();
    let error = flooding.solve(&NetSettings::default()).unwrap_err();
    let HelperError::Spawn(source) = &error else {
        panic!("{error}");
    };
    assert_eq!(source.kind(), io::ErrorKind::FileTooLarge);
}
