//! Spec: docs/spec/store.md
//!
//! The Conda helper, through `Spawn`: one process per request, the request
//! frame on its standard input and one response frame on its standard
//! output. The helper gets the run's proxy and certificate variables and no
//! other variable: no token, no `HOME`, no `PATH`. Its answer is advisory;
//! [`super::records::locked`] checks a solve and [`super::package`] hashes
//! every download again.

use super::protocol::{
    self, Archive, DownloadRequest, DownloadedFile, ErrorResponse, FrameError, Request, Response,
    SolveRequest, SolvedPackage, VirtualPackage,
};
use super::virtuals::PLATFORM;
use crate::fetch::download::Fetch;
use crate::port::{Launch, NetSettings, Spawn};
use std::ffi::OsString;
use std::io;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

/// Why a request to the helper has no answer: `E0307`.
#[derive(Debug, thiserror::Error)]
pub enum HelperError {
    #[error("the request does not fit a frame: {0}")]
    Request(#[source] FrameError),
    #[error("{} is not UTF-8, and a frame holds text", .0.display())]
    Path(PathBuf),
    #[error("cannot run the Conda helper: {0}")]
    Spawn(#[source] io::Error),
    #[error("the Conda helper ended{}: {stderr}", .code.map(|code| format!(" with status {code}")).unwrap_or_else(|| " by a signal".to_owned()))]
    Ended { code: Option<i32>, stderr: String },
    #[error("the Conda helper's answer is not a frame: {0}")]
    Response(#[source] FrameError),
    #[error("the Conda helper answered attempt {got}, and attempt {sent} was asked")]
    Attempt { sent: u64, got: u64 },
    #[error("the Conda helper answered {request} with another kind of response")]
    Kind { request: &'static str },
    #[error("{message}")]
    Refused { message: String },
}

impl HelperError {
    /// The diagnostic's code in docs/spec/cli.md.
    pub fn code(&self) -> &'static str {
        "E0307"
    }
}

/// What one tool's solve is asked with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Solve {
    /// The channel URLs in priority order, as they are requested: after the
    /// mirror rewrite.
    pub channels: Vec<String>,
    /// The package with its version, then `with`.
    pub specs: Vec<String>,
    pub virtual_packages: Vec<VirtualPackage>,
}

/// The match specifications of a tool: `package`, limited to `version` when
/// the tool has one, and then each entry of `with`.
pub fn specs<'a>(
    package: &str,
    version: Option<&str>,
    with: impl IntoIterator<Item = &'a str>,
) -> Vec<String> {
    let own = version.map_or_else(|| package.to_owned(), |v| match_spec(package, v));
    let dependency = |spec: &str| match spec.find([' ', '=', '<', '>', '!', '~']) {
        Some(at) => {
            let (name, constraint) = spec.split_at(at);
            match_spec(name, constraint.trim_start())
        }
        None => spec.to_owned(),
    };
    std::iter::once(own)
        .chain(with.into_iter().map(dependency))
        .collect()
}

/// Render the manifest's optional operators for the helper's strict parser.
/// An unqualified version is a prefix, not an exact equality.
fn match_spec(package: &str, constraint: &str) -> String {
    let mut spec = package.to_owned();
    spec.push(' ');
    for clause in constraint.split_inclusive([',', '|']) {
        if !clause.starts_with(['=', '<', '>', '!', '~']) && !clause.contains('*') {
            spec.push('=');
        }
        spec.push_str(clause);
    }
    spec
}

/// The `Spawn` the Conda helper is started through: the adapter's, which
/// starts only a helper it admits (`gripsack-host::proc::conda`).
#[derive(Clone, Copy)]
pub struct HelperProcess<'a>(pub &'a dyn Spawn);

impl std::fmt::Debug for HelperProcess<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HelperProcess")
    }
}

/// The helper at `program`, an absolute path, started through `spawn`.
#[derive(Debug)]
pub struct Helper<'a, S: ?Sized> {
    spawn: &'a S,
    program: OsString,
    env: Vec<(OsString, OsString)>,
}

impl<'a, S: Spawn + ?Sized> Helper<'a, S> {
    pub fn new(spawn: &'a S, program: &Path, network: &NetSettings) -> Self {
        Self {
            spawn,
            program: program.as_os_str().to_owned(),
            env: network
                .variables()
                .map(|(name, value)| (name.into(), value.to_owned()))
                .collect(),
        }
    }

    /// One process, one request, one response for this attempt.
    fn exchange(&self, request: &Request, dir: &Path) -> Result<Response, HelperError> {
        let launch = Launch {
            program: self.program.clone(),
            args: Vec::new(),
            env: self.env.clone(),
            unset: Vec::new(),
            dir: dir.to_owned(),
            input: protocol::encode_request(request).map_err(HelperError::Request)?,
        };
        let status = self.spawn.run(&launch).map_err(HelperError::Spawn)?;
        // A frame is read whatever the status was: a helper that refuses
        // says why in an `error` response and then exits with a failure.
        let response = protocol::decode_response(&status.stdout);
        let sent = request.attempt();
        match response {
            Ok(Response::Error(ErrorResponse { attempt, message })) => {
                Err(match attempt.filter(|got| *got != sent) {
                    Some(got) => HelperError::Attempt { sent, got },
                    None => HelperError::Refused { message },
                })
            }
            _ if !status.success() => Err(HelperError::Ended {
                code: status.code,
                stderr: String::from_utf8_lossy(&status.stderr).trim().to_owned(),
            }),
            Err(error) => Err(HelperError::Response(error)),
            Ok(response) => Ok(response),
        }
    }

    /// Solve one tool for `linux-64`. `scratch` is any existing absolute
    /// directory; nothing is written there.
    pub fn solve(
        &self,
        attempt: u64,
        solve: &Solve,
        scratch: &Path,
    ) -> Result<Vec<SolvedPackage>, HelperError> {
        self.solve_with_cache(attempt, solve, scratch, None)
    }

    /// [`Self::solve`] with an optional persistent repodata cache directory
    /// (`$GRIPSACK_HOME/cache/conda-repodata`, mode `0700`; `#864`).
    pub fn solve_with_cache(
        &self,
        attempt: u64,
        solve: &Solve,
        scratch: &Path,
        cache_dir: Option<&Path>,
    ) -> Result<Vec<SolvedPackage>, HelperError> {
        let cache_dir = cache_dir
            .map(|dir| {
                dir.to_str()
                    .map(str::to_owned)
                    .ok_or_else(|| HelperError::Path(dir.to_owned()))
            })
            .transpose()?;
        let request = Request::Solve(SolveRequest {
            attempt,
            channels: solve.channels.clone(),
            specs: solve.specs.clone(),
            platform: PLATFORM.to_owned(),
            virtual_packages: solve.virtual_packages.clone(),
            cache_dir,
        });
        match self.exchange(&request, scratch)? {
            Response::Solved(solved) if solved.attempt == attempt => Ok(solved.packages),
            Response::Solved(solved) => Err(HelperError::Attempt {
                sent: attempt,
                got: solved.attempt,
            }),
            Response::Downloaded(_) | Response::Error(_) => {
                Err(HelperError::Kind { request: "solve" })
            }
        }
    }

    /// Download `archives` into the empty directory `directory`, one file
    /// each, named by the digest it must have. What comes back is what the
    /// helper says it wrote; nothing of it is believed.
    pub fn download(
        &self,
        attempt: u64,
        archives: &[Fetch],
        directory: &Path,
        max_bytes: NonZeroU64,
    ) -> Result<Vec<DownloadedFile>, HelperError> {
        let text = directory
            .to_str()
            .ok_or_else(|| HelperError::Path(directory.to_owned()))?;
        let request = Request::Download(DownloadRequest {
            attempt,
            archives: archives
                .iter()
                .map(|fetch| Archive {
                    url: fetch.url().to_owned(),
                    sha256: fetch.sha256().to_string(),
                })
                .collect(),
            directory: text.to_owned(),
            max_bytes,
        });
        match self.exchange(&request, directory)? {
            Response::Downloaded(done) if done.attempt == attempt => Ok(done.files),
            Response::Downloaded(done) => Err(HelperError::Attempt {
                sent: attempt,
                got: done.attempt,
            }),
            Response::Solved(_) | Response::Error(_) => Err(HelperError::Kind {
                request: "download",
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetch::conda::protocol::{DownloadedResponse, SolvedResponse};
    use crate::fetch::conda::virtuals::virtual_packages;
    use crate::port::{Errno, MemSpawn, Status};
    use crate::store::Sha256;

    const HELPER: &str = "/opt/gripsack/gripsack-conda";

    fn answering(answer: impl Fn(&Request) -> Response + Send + Sync + 'static) -> MemSpawn {
        MemSpawn::new().program(HELPER, move |launch| {
            let request = protocol::decode_request(&launch.input).unwrap();
            Status {
                stdout: protocol::encode_response(&answer(&request)).unwrap(),
                ..Status::exited(0)
            }
        })
    }

    fn jq() -> SolvedPackage {
        SolvedPackage {
            name: "jq".into(),
            version: "1.7".to_owned().try_into().unwrap(),
            build: "h0_0".into(),
            subdir: "linux-64".into(),
            file_name: "jq-1.7-h0_0.conda".into(),
            sha256: Sha256::of(b"jq").to_string(),
            size: 2,
            channel: 0,
        }
    }

    fn solve() -> Solve {
        Solve {
            channels: vec!["https://mirror.corp.example/conda-forge".into()],
            specs: specs("jq", Some("1.7"), ["oniguruma >=6.9"]),
            virtual_packages: virtual_packages((2, 28)),
        }
    }

    fn solved(request: &Request) -> Response {
        Response::Solved(SolvedResponse {
            attempt: request.attempt(),
            packages: vec![jq()],
        })
    }

    #[test]
    fn the_specs_are_the_package_with_its_version_and_then_with() {
        assert_eq!(specs("jq", None, []), ["jq"]);
        assert_eq!(
            specs("python", Some(">=3.12,<3.14"), ["pip", "numpy 2.*"]),
            ["python >=3.12,<3.14", "pip", "numpy 2.*"]
        );
        assert_eq!(
            specs("python", Some("3.13"), ["yaml 0.2", "tool>=1,2|3.*"]),
            ["python =3.13", "yaml =0.2", "tool >=1,=2|3.*"]
        );
    }

    #[test]
    fn a_solve_is_one_process_given_one_frame() {
        let spawn = answering(solved);
        let helper = Helper::new(&spawn, Path::new(HELPER), &NetSettings::default());
        let packages = helper.solve(3, &solve(), Path::new("/state")).unwrap();
        assert_eq!(packages, [jq()]);
        let launches = spawn.launches();
        assert_eq!(launches.len(), 1);
        let launch = &launches[0];
        assert_eq!(launch.program, HELPER);
        assert!(launch.args.is_empty());
        assert_eq!(launch.dir, Path::new("/state"));
        let Request::Solve(sent) = protocol::decode_request(&launch.input).unwrap() else {
            panic!("not a solve");
        };
        assert_eq!(sent.attempt, 3);
        assert_eq!(sent.platform, "linux-64");
        assert_eq!(sent.channels, ["https://mirror.corp.example/conda-forge"]);
        assert_eq!(sent.specs, ["jq =1.7", "oniguruma >=6.9"]);
        assert!(
            sent.virtual_packages
                .iter()
                .any(|package| package.name == "__glibc" && package.version.as_str() == "2.28")
        );
    }

    // claim: NET-2
    // claim: NET-5
    #[test]
    fn the_helper_gets_the_proxy_and_the_certificates_and_nothing_else() {
        let spawn = answering(solved);
        let network = NetSettings::new(
            [
                ("HTTPS_PROXY", "http://proxy.corp.example:3128"),
                ("HTTP_PROXY", "http://proxy.corp.example:3128"),
                ("NO_PROXY", "localhost"),
                ("SSL_CERT_FILE", "/etc/corp/ca.pem"),
                ("GH_TOKEN", "canary"),
                ("GITHUB_TOKEN", "canary"),
                ("GH_ENTERPRISE_TOKEN", "canary"),
                ("HOME", "/home/u"),
                ("PATH", "/usr/bin"),
            ]
            .map(|(name, value)| (name.into(), value.into())),
        );
        let helper = Helper::new(&spawn, Path::new(HELPER), &network);
        helper.solve(1, &solve(), Path::new("/state")).unwrap();
        let launch = &spawn.launches()[0];
        let names: Vec<_> = launch.env.iter().map(|(name, _)| name.clone()).collect();
        assert_eq!(names, ["HTTPS_PROXY", "NO_PROXY", "SSL_CERT_FILE"]);
        assert!(launch.env.iter().all(|(_, value)| value != "canary"));
        assert!(!launch.input.windows(6).any(|part| part == b"canary"));
    }

    #[test]
    fn a_download_names_the_directory_and_what_each_file_must_hash_to() {
        let spawn = answering(|request| {
            let Request::Download(request) = request else {
                panic!("not a download");
            };
            Response::Downloaded(DownloadedResponse {
                attempt: request.attempt,
                files: request
                    .archives
                    .iter()
                    .map(|archive| DownloadedFile {
                        sha256: archive.sha256.clone(),
                        size: 2,
                    })
                    .collect(),
            })
        });
        let helper = Helper::new(&spawn, Path::new(HELPER), &NetSettings::default());
        let fetch = Fetch::direct("https://c.example/noarch/jq-1.conda", Sha256::of(b"jq"));
        let files = helper
            .download(
                9,
                &[fetch],
                Path::new("/state/staging/4"),
                NonZeroU64::new(1 << 20).unwrap(),
            )
            .unwrap();
        assert_eq!(files.len(), 1);
        let launch = &spawn.launches()[0];
        assert_eq!(launch.dir, Path::new("/state/staging/4"));
        let Request::Download(sent) = protocol::decode_request(&launch.input).unwrap() else {
            panic!("not a download");
        };
        assert_eq!(sent.directory, "/state/staging/4");
        assert_eq!(sent.max_bytes.get(), 1 << 20);
        assert_eq!(
            sent.archives,
            [Archive {
                url: "https://c.example/noarch/jq-1.conda".into(),
                sha256: Sha256::of(b"jq").to_string(),
            }]
        );
    }

    #[test]
    fn an_error_response_is_the_helpers_message_whatever_the_status() {
        let spawn = MemSpawn::new().program(HELPER, |launch| {
            let request = protocol::decode_request(&launch.input).unwrap();
            let refusal = Response::Error(ErrorResponse {
                attempt: Some(request.attempt()),
                message: "the solve failed: nothing provides jq 9".into(),
            });
            Status {
                stdout: protocol::encode_response(&refusal).unwrap(),
                ..Status::exited(1)
            }
        });
        let helper = Helper::new(&spawn, Path::new(HELPER), &NetSettings::default());
        let error = helper.solve(1, &solve(), Path::new("/state")).unwrap_err();
        assert_eq!(error.code(), "E0307");
        assert_eq!(error.to_string(), "the solve failed: nothing provides jq 9");
    }

    #[test]
    fn an_answer_for_another_attempt_or_of_another_kind_is_refused() {
        let stale = answering(|request| {
            Response::Solved(SolvedResponse {
                attempt: request.attempt() + 1,
                packages: Vec::new(),
            })
        });
        let helper = Helper::new(&stale, Path::new(HELPER), &NetSettings::default());
        assert!(matches!(
            helper.solve(5, &solve(), Path::new("/state")),
            Err(HelperError::Attempt { sent: 5, got: 6 })
        ));

        let stale_error = answering(|request| {
            Response::Error(ErrorResponse {
                attempt: Some(request.attempt() + 1),
                message: "old".into(),
            })
        });
        let helper = Helper::new(&stale_error, Path::new(HELPER), &NetSettings::default());
        assert!(matches!(
            helper.solve(5, &solve(), Path::new("/state")),
            Err(HelperError::Attempt { sent: 5, got: 6 })
        ));

        let confused = answering(|request| {
            Response::Downloaded(DownloadedResponse {
                attempt: request.attempt(),
                files: Vec::new(),
            })
        });
        let helper = Helper::new(&confused, Path::new(HELPER), &NetSettings::default());
        assert!(matches!(
            helper.solve(5, &solve(), Path::new("/state")),
            Err(HelperError::Kind { request: "solve" })
        ));
    }

    #[test]
    fn a_helper_that_fails_without_a_frame_is_named_with_its_status_and_stderr() {
        let spawn = MemSpawn::new().program(HELPER, |_| Status {
            code: Some(101),
            stdout: b"half".to_vec(),
            stderr: b"thread 'main' panicked\n".to_vec(),
        });
        let helper = Helper::new(&spawn, Path::new(HELPER), &NetSettings::default());
        let error = helper.solve(1, &solve(), Path::new("/state")).unwrap_err();
        let HelperError::Ended { code, stderr } = &error else {
            panic!("{error}");
        };
        assert_eq!(
            (*code, stderr.as_str()),
            (Some(101), "thread 'main' panicked")
        );
        assert_eq!(error.code(), "E0307");
    }

    #[test]
    fn output_that_is_not_one_frame_and_a_helper_that_cannot_start_are_refused() {
        let garbled = MemSpawn::new().program(HELPER, |_| Status {
            stdout: b"{\"protocol\":5}".to_vec(),
            ..Status::exited(0)
        });
        let helper = Helper::new(&garbled, Path::new(HELPER), &NetSettings::default());
        assert!(matches!(
            helper.solve(1, &solve(), Path::new("/state")),
            Err(HelperError::Response(_))
        ));

        let old = MemSpawn::new().program(HELPER, |_| {
            let json = br#"{"protocol":4,"payload":{"kind":"resolved","attempt":1}}"#;
            let mut frame = (json.len() as u64).to_le_bytes().to_vec();
            frame.extend_from_slice(json);
            Status {
                stdout: frame,
                ..Status::exited(0)
            }
        });
        let helper = Helper::new(&old, Path::new(HELPER), &NetSettings::default());
        assert!(matches!(
            helper.solve(1, &solve(), Path::new("/state")),
            Err(HelperError::Response(FrameError::Version(4)))
        ));

        let absent = MemSpawn::new();
        let helper = Helper::new(&absent, Path::new(HELPER), &NetSettings::default());
        assert!(matches!(
            helper.solve(1, &solve(), Path::new("/state")),
            Err(HelperError::Spawn(_))
        ));
        let failing = answering(solved);
        failing.fail_at(0, Errno::IO);
        let helper = Helper::new(&failing, Path::new(HELPER), &NetSettings::default());
        assert!(matches!(
            helper.solve(1, &solve(), Path::new("/state")),
            Err(HelperError::Spawn(_))
        ));
    }
}
