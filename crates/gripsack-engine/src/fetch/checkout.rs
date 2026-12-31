//! Spec: docs/spec/lock.md
//!
//! Running `git` for a `git:` tool, through `Spawn`. What is run is decided
//! in `fetch/git.rs` (which revisions are safe arguments, the steps of a
//! checkout, what an object ID looks like); this module launches those steps
//! in order and stops at the first that fails.

use super::git::{self, FETCH_MACHINERY, GitError, Step};
use crate::port::{Fs, Host, Launch, Name, NetSettings, Spawn};
use crate::store::Home;
use crate::store::object::{self, Staged};
use std::ffi::OsString;
use std::io;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum GitRunError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("cannot run git: {0}")]
    Spawn(#[source] io::Error),
    #[error("git {step} failed{}: {stderr}", .code.map(|code| format!(" with status {code}")).unwrap_or_default())]
    Failed {
        /// The subcommand, such as `fetch`.
        step: String,
        code: Option<i32>,
        stderr: String,
    },
}

/// Why a checkout did not become a tree in `staging/`.
#[derive(Debug, thiserror::Error)]
pub enum TreeError {
    /// `git` did not run, or one of its steps failed.
    #[error(transparent)]
    Git(#[from] GitRunError),
    /// The staging directory could not be made, or git's own directory
    /// could not be removed from the checkout.
    #[error("io: {0}")]
    Io(#[from] io::Error),
}

/// `git` as found on the host's `PATH`, with the host's `HOME`, the run's
/// proxy and certificates and no other variable of the caller: no token, and
/// never a prompt for credentials.
pub struct Git<'a, S> {
    spawn: &'a S,
    task: crate::progress::Task<'a>,
    env: Vec<(OsString, OsString)>,
}

impl<'a, S: Spawn> Git<'a, S> {
    pub fn new(
        spawn: &'a S,
        host: &Host,
        network: &NetSettings,
        task: crate::progress::Task<'a>,
    ) -> Self {
        let mut env: Vec<(OsString, OsString)> = ["PATH", "HOME"]
            .into_iter()
            .filter_map(|name| Some((name.into(), host.var(name)?.to_owned())))
            .collect();
        env.push(("GIT_TERMINAL_PROMPT".into(), "0".into()));
        env.extend(git::network_env(network));
        Self { spawn, env, task }
    }

    fn run(&self, step: &Step, dir: &Path) -> Result<Vec<u8>, GitRunError> {
        let launch = Launch {
            program: "git".into(),
            args: step.args.iter().map(OsString::from).collect(),
            env: self.env.clone(),
            unset: Vec::new(),
            dir: dir.to_owned(),
            input: Vec::new(),
        };
        let status = self.spawn.run(&launch).map_err(GitRunError::Spawn)?;
        if status.success() {
            Ok(status.stdout)
        } else {
            Err(GitRunError::Failed {
                step: step.args.first().cloned().unwrap_or_default(),
                code: status.code,
                stderr: String::from_utf8_lossy(&status.stderr).trim().to_owned(),
            })
        }
    }

    /// The commit the remote's default branch points at: what a `git:` tool
    /// without a revision is locked to. `scratch` is any existing absolute
    /// directory; nothing is written there.
    pub fn head(&self, url: &str, scratch: &Path) -> Result<String, GitRunError> {
        let output = self.run(&git::ls_remote_head(url), scratch)?;
        Ok(git::parse_object_id(&output)?)
    }

    /// Check out exactly `rev` of `url` into the empty directory `dest` and
    /// return the commit it is. `dest` then also holds git's own directory:
    /// [`strip`] removes it before the tree is sealed.
    pub fn checkout(&self, url: &str, rev: &str, dest: &Path) -> Result<String, GitRunError> {
        let mut output = Vec::new();
        for step in git::checkout(url, rev)? {
            output = match step.args.first().map(String::as_str) {
                Some("fetch") => self.task.during("download", || self.run(&step, dest)),
                Some("checkout") => self.task.during("unpack", || self.run(&step, dest)),
                _ => self.run(&step, dest),
            }?;
        }
        Ok(git::parse_object_id(&output)?)
    }

    /// Exactly `rev` of `url` as a tree in `staging/`, without git's own
    /// directory, and the commit it is. Locking a `git:` tool and fetching a
    /// locked one again both seal this tree, so both name it by one digest
    /// (docs/spec/lock.md). `state` is the path of the directory `home` is of,
    /// where `git` is started. A checkout that fails leaves nothing staged.
    ///
    /// # Errors
    ///
    /// [`TreeError::Git`] when `git` cannot be run or a step fails;
    /// [`TreeError::Io`] when the staging directory cannot be made or
    /// cleared of git's directory.
    pub fn tree<F: Fs>(
        &self,
        fs: &F,
        home: &Home<F::Dir>,
        state: &Path,
        url: &str,
        rev: &str,
    ) -> Result<(Staged<F::Dir>, String), TreeError> {
        let staged = object::stage(home, fs)?;
        let dest = state.join("staging").join(staged.name().as_path());
        let fetched = self
            .checkout(url, rev, &dest)
            .map_err(TreeError::from)
            .and_then(|commit| Ok(strip(fs, staged.root()).map(|()| commit)?));
        match fetched {
            Ok(commit) => Ok((staged, commit)),
            Err(error) => {
                object::abandon(staged, home, fs);
                Err(error)
            }
        }
    }
}

/// Remove git's own directory from a checkout. Its pack layout differs from
/// fetch to fetch, so it must not reach the tree digest or the store.
pub fn strip<F: Fs>(fs: &F, checkout: &F::Dir) -> io::Result<()> {
    fs.remove_tree(checkout, &Name::new(FETCH_MACHINERY)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::{Errno, FsRead, MemFs, MemSpawn, Permissions, Status};
    use std::ffi::OsStr;

    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

    fn host() -> Host {
        Host::new(
            [
                ("PATH", "/usr/bin"),
                ("HOME", "/home/u"),
                ("GRIPSACK_HOME", "/state"),
            ]
            .map(|(name, value)| (name.into(), value.into())),
            None,
            [],
        )
    }

    /// A `git` that succeeds, prints a commit for the two steps that print
    /// one, and fails `failing` with status 128.
    fn fake(failing: Option<&'static str>) -> MemSpawn {
        MemSpawn::new().program("git", move |launch| {
            let step = launch.args.first().and_then(|step| step.to_str());
            if step == failing {
                return Status {
                    code: Some(128),
                    stdout: Vec::new(),
                    stderr: b"fatal: no such thing\n".to_vec(),
                };
            }
            let stdout = match step {
                Some("ls-remote") => format!("{COMMIT}\tHEAD\n"),
                Some("rev-parse") => format!("{COMMIT}\n"),
                _ => String::new(),
            };
            Status {
                stdout: stdout.into_bytes(),
                ..Status::exited(0)
            }
        })
    }

    #[test]
    fn a_checkout_runs_every_step_in_the_destination_and_returns_the_commit() {
        let spawn = fake(None);
        let git = Git::new(&spawn, &host(), &NetSettings::default(), Default::default());
        let commit = git
            .checkout(
                "https://example.test/r.git",
                "v1",
                Path::new("/state/staging/x"),
            )
            .unwrap();
        assert_eq!(commit, COMMIT);
        let launches = spawn.launches();
        let steps: Vec<&OsStr> = launches.iter().map(|launch| &*launch.args[0]).collect();
        assert_eq!(steps, ["init", "remote", "fetch", "checkout", "rev-parse"]);
        for launch in &launches {
            assert_eq!(launch.program, "git");
            assert_eq!(launch.dir, Path::new("/state/staging/x"));
            let names: Vec<&OsStr> = launch.env.iter().map(|(name, _)| &**name).collect();
            assert_eq!(names, ["PATH", "HOME", "GIT_TERMINAL_PROMPT"]);
        }
    }

    // claim: NET-2
    // claim: NET-5
    #[test]
    fn git_gets_the_proxy_and_the_certificates_and_never_a_token() {
        let spawn = fake(None);
        let network = NetSettings::new(
            [
                ("https_proxy", "http://proxy.corp.example:3128"),
                ("SSL_CERT_FILE", "/etc/corp/ca.pem"),
                ("GH_TOKEN", "canary"),
                ("GH_ENTERPRISE_TOKEN", "canary"),
            ]
            .map(|(name, value)| (name.into(), value.into())),
        );
        let git = Git::new(&spawn, &host(), &network, Default::default());
        git.checkout("https://example.test/r.git", "v1", Path::new("/d"))
            .unwrap();
        for launch in spawn.launches() {
            let names: Vec<&OsStr> = launch.env.iter().map(|(name, _)| &**name).collect();
            assert_eq!(
                names,
                [
                    "PATH",
                    "HOME",
                    "GIT_TERMINAL_PROMPT",
                    "SSL_CERT_FILE",
                    "https_proxy",
                    "GIT_SSL_CAINFO"
                ]
            );
            assert!(launch.env.iter().all(|(_, value)| value != "canary"));
        }
    }

    #[test]
    fn head_reads_the_object_id_git_printed() {
        let spawn = fake(None);
        let git = Git::new(&spawn, &host(), &NetSettings::default(), Default::default());
        assert_eq!(
            git.head("https://example.test/r.git", Path::new("/state"))
                .unwrap(),
            COMMIT
        );
        let args = &spawn.launches()[0].args;
        assert_eq!(args[..2], ["ls-remote", "--"]);
    }

    #[test]
    fn the_first_failing_step_stops_the_checkout() {
        let spawn = fake(Some("fetch"));
        let git = Git::new(&spawn, &host(), &NetSettings::default(), Default::default());
        let error = git.checkout("u", "main", Path::new("/d")).unwrap_err();
        let GitRunError::Failed { step, code, stderr } = error else {
            panic!("{error}");
        };
        assert_eq!((step.as_str(), code), ("fetch", Some(128)));
        assert_eq!(stderr, "fatal: no such thing");
        assert_eq!(spawn.launches().len(), 3);
    }

    #[test]
    fn an_unsafe_revision_and_a_missing_git_start_nothing_more() {
        let spawn = fake(None);
        let git = Git::new(&spawn, &host(), &NetSettings::default(), Default::default());
        let error = git
            .checkout("u", "--upload-pack=x", Path::new("/d"))
            .unwrap_err();
        assert!(matches!(error, GitRunError::Git(GitError::InvalidRev(_))));
        assert!(spawn.launches().is_empty());

        spawn.fail_at(0, Errno::NOENT);
        let error = git.checkout("u", "main", Path::new("/d")).unwrap_err();
        assert!(matches!(error, GitRunError::Spawn(_)));
        assert_eq!(spawn.launches().len(), 1);
    }

    #[test]
    fn strip_removes_gits_directory_and_nothing_else() {
        let fs = MemFs::new();
        let root = fs.root().unwrap();
        let name = |text: &str| Name::new(text).unwrap();
        fs.create_dir(&root, &name(".git"), Permissions::new(0o755))
            .unwrap();
        let dot_git = fs.open_dir(&root, &name(".git")).unwrap();
        fs.create_file(&dot_git, &name("HEAD"), Permissions::new(0o644))
            .unwrap();
        fs.create_file(&root, &name("README"), Permissions::new(0o644))
            .unwrap();
        strip(&fs, &root).unwrap();
        assert_eq!(fs.read_dir(&root).unwrap(), [name("README")]);
    }
}
