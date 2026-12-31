//! Spec: docs/spec/lock.md
//!
//! One tool of the plan on its way to a pin: what is asked for it, on which
//! thread, and what is made of the answer (docs/spec/lock.md).

use super::block::Declared;
use super::download::{Staged, state_refusal};
use super::report::{Held, Line};
use super::{LockCaps, conda, source, url_parts};
use crate::fetch::github::{ListError, Release, Repository};
use crate::fetch::{FetchCaps, workers};
use crate::port::{Fs, Locks, Net, NetLimits, Spawn, Spool};
use crate::progress::{Event, Progress};
use crate::store::{StoreError, object};
use crate::workspace::Workspace;
use gripsack_kernel::lock as plan;
use gripsack_manifest::diag::{Code, Diagnostic, FetchCode, LockCode};
use gripsack_manifest::lock::{self as lockfile, LockedTool, Sibling, Trust};
use gripsack_manifest::model::{self, Source};
use gripsack_manifest::names::{HttpsUrl, RelPath};
use std::path::Path;
use std::thread::{Scope, ScopedJoinHandle};
use std::time::Duration;

/// One tool to resolve.
pub(super) struct Job<'a, F: Fs, N, S, P, L> {
    pub(super) caps: &'a LockCaps<'a, F, N, S, P, L>,
    pub(super) ws: &'a Workspace<F::Dir>,
    pub(super) declared: Declared<'a>,
    pub(super) previous_packages: &'a [lockfile::Package],
    /// What the lock keeps of the pin for other platforms.
    pub(super) siblings: Vec<Sibling>,
}

pub(super) type Listing = Result<Vec<Release>, ListError>;

pub(super) enum Remote<'a> {
    Github(
        Repository<'a>,
        Option<ScopedJoinHandle<'a, (Listing, Option<Duration>)>>,
        // The pages of the release list one lookup may ask for at once.
        usize,
    ),
    Url(&'a HttpsUrl),
}

pub(super) enum Input<'a> {
    Asset(Remote<'a>),
    Parts(&'a model::Map<RelPath, HttpsUrl>),
    Git(&'a str),
    Path(&'a RelPath),
    Editable(&'a RelPath),
    Conda(&'a str),
}

/// The selected release and the private output of its worker. Neither is a pin yet.
pub(super) struct PreparedPin<D> {
    pub(super) staged: Staged<D>,
    pub(super) url: HttpsUrl,
    pub(super) asset_id: Option<u64>,
    pub(super) version: String,
    pub(super) detail: String,
    pub(super) alternatives: Option<Vec<String>>,
    pub(super) held: Option<Held>,
    pub(super) trust: Trust,
}

type TimedPin<D> = (
    Vec<(&'static str, Duration)>,
    Result<PreparedPin<D>, Diagnostic>,
);

pub(super) enum Pending<'s, D> {
    Worker(ScopedJoinHandle<'s, TimedPin<D>>),
    Inline(TimedPin<D>),
    Failed(Diagnostic),
    Git(&'s str),
    Path(&'s RelPath),
    Editable(&'s RelPath),
    Conda(&'s str),
    Parts(&'s model::Map<RelPath, HttpsUrl>),
}

pub(super) struct Pinning<'a, F: Fs, N, P> {
    pub(super) caps: FetchCaps<'a, F, N, P>,
    pub(super) path: &'a Path,
    pub(super) declared: Declared<'a>,
    pub(super) progress: Progress<'a>,
}

impl<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks> Job<'_, F, N, S, P, L> {
    pub(super) fn task(&self) -> crate::progress::Task<'_> {
        self.caps.progress.task(self.declared.name.as_str())
    }

    pub(super) fn refuse(&self, code: Code, message: impl std::fmt::Display) -> Diagnostic {
        self.declared.refuse(code, message)
    }

    pub(super) fn bounds(&self) -> NetLimits {
        NetLimits {
            bytes: self.caps.downloads.limits.download_bytes.get(),
            time: self.caps.downloads.time,
        }
    }

    pub(super) fn start<'scope, 'env: 'scope>(
        &'env self,
        scope: &'scope Scope<'scope, 'env>,
        parallel: bool,
        width: usize,
    ) -> Input<'scope> {
        match &self.declared.tool.value.source {
            Source::Github { host, owner, repo } => {
                let repository = Repository {
                    host: host.as_ref(),
                    owner,
                    repo,
                };
                let clock = self.caps.progress.clock();
                let worker = if parallel {
                    let (net, mirrors, bounds) =
                        (self.caps.net, self.caps.downloads.mirrors, self.bounds());
                    // If the OS declines a thread, perform the same first
                    // request inline when this tool reaches the queue head.
                    std::thread::Builder::new()
                        .spawn_scoped(scope, move || {
                            let start = clock.map(|c| (c, c.now()));
                            let listing = repository.list(net, mirrors, bounds, width);
                            (listing, start.map(|(c, t)| c.now().saturating_sub(t)))
                        })
                        .ok()
                } else {
                    None
                };
                Input::Asset(Remote::Github(repository, worker, width))
            }
            Source::Url(url) => Input::Asset(Remote::Url(url)),
            Source::UrlParts(parts) => Input::Parts(parts),
            Source::Git { url } => Input::Git(url.as_str()),
            Source::Path(path) => Input::Path(path),
            Source::Editable(path) => Input::Editable(path),
            Source::Conda { package } => Input::Conda(package.as_str()),
        }
    }

    pub(super) fn submit<'s, 'env: 's>(
        &'env self,
        scope: &'s Scope<'s, 'env>,
        input: Input<'s>,
        parallel: bool,
    ) -> Pending<'s, F::Dir> {
        let remote = match input {
            Input::Git(url) => return Pending::Git(url),
            Input::Path(path) => return Pending::Path(path),
            Input::Editable(path) => return Pending::Editable(path),
            Input::Conda(package) => return Pending::Conda(package),
            Input::Parts(parts) => return Pending::Parts(parts),
            Input::Asset(remote) => remote,
        };
        let caps = self.fetch_caps();
        let (path, declared, clock) = (
            self.caps.state.path(),
            self.declared,
            self.caps.progress.clock(),
        );
        let work = move || {
            let times = std::cell::RefCell::new(Vec::new());
            let observe = |event: Event<'_>| {
                if let Event::Elapsed { phase, time, .. } = event {
                    times.borrow_mut().push((phase, time));
                }
            };
            let pin = Pinning {
                caps,
                path,
                declared,
                progress: Progress::new(&observe, clock),
            };
            let staged = match remote {
                Remote::Github(repo, worker, width) => pin.stage_listed(repo, worker, width),
                Remote::Url(url) => pin.url(url),
            };
            (times.into_inner(), staged)
        };
        if !parallel {
            return Pending::Inline(work());
        }
        match workers::start(scope, work) {
            Ok(handle) => Pending::Worker(handle),
            Err(error) => Pending::Failed(
                self.refuse(Code::Fetch(FetchCode::DownloadFailed), error)
                    .help("retry the lock command"),
            ),
        }
    }

    pub(super) fn finish(
        &self,
        pending: Pending<'_, F::Dir>,
        refusals: usize,
    ) -> Result<Option<(LockedTool, Line)>, Diagnostic> {
        let (times, pin) = match pending {
            Pending::Worker(worker) => worker.join().map_err(|_| {
                self.refuse(
                    Code::Fetch(FetchCode::DownloadFailed),
                    "the pin worker stopped",
                )
                .help("retry the lock command")
            })?,
            Pending::Inline(result) => result,
            Pending::Failed(error) => return Err(error),
            Pending::Git(url) => return source::git(self, url).map(Some),
            Pending::Path(path) => {
                return self
                    .task()
                    .during("inspect", || source::path(self, path))
                    .map(Some);
            }
            Pending::Editable(path) => {
                return self
                    .task()
                    .during("inspect", || source::editable(self, path))
                    .map(Some);
            }
            Pending::Conda(package) => return conda::pin(self, package).map(Some),
            Pending::Parts(parts) => return url_parts::pin(self, parts, refusals),
        };
        for (phase, time) in times {
            self.caps.progress.report(Event::Elapsed {
                subject: self.declared.name.as_str(),
                phase,
                time,
            });
        }
        let pin = pin?;
        let validated = if plan::publish_pin(refusals) {
            self.publish(pin.staged).map(Some)
        } else {
            // Keep all independent diagnostics, even after the first failure.
            let exposed = self.exposed(&pin.staged);
            object::abandon(pin.staged.staged, self.caps.state.home(), self.caps.fs);
            exposed.map(|_| None)
        };
        let done = validated.map_err(|diagnostic| {
            let Some(others) = &pin.alternatives else {
                return diagnostic;
            };
            if !matches!(
                diagnostic.code,
                Code::Lock(LockCode::AssetCannotRun) | Code::Lock(LockCode::GlibcTooNew)
            ) {
                return diagnostic;
            }
            if others.is_empty() {
                diagnostic.note(format!(
                    "`{}` is the only asset of release `{}` for Linux x86_64",
                    pin.detail, pin.version
                ))
            } else {
                diagnostic.note(format!(
                    "`{}` was chosen; the other candidates of release `{}`: {}",
                    pin.detail,
                    pin.version,
                    others.join(", ")
                ))
            }
        })?;
        Ok(done.map(|done| {
            let platform = self.declared.platform(Some(pin.url), pin.asset_id, &done);
            let mut line = self.declared.line(&pin.version, pin.detail, &done.bin);
            line.held = pin.held;
            line.trust = Some(pin.trust);
            (
                self.declared.locked(
                    pin.version,
                    self.declared.inferred(pin.alternatives.is_some()),
                    Some(pin.trust),
                    platform,
                ),
                line,
            )
        }))
    }

    /// What one of this job's downloads may use.
    pub(super) fn fetch_caps(&self) -> FetchCaps<'_, F, N, P> {
        FetchCaps {
            fs: self.caps.fs,
            net: self.caps.net,
            spool: self.caps.spool,
            home: self.caps.state.home(),
            mirrors: self.caps.downloads.mirrors,
            time: self.caps.downloads.time,
            limits: self.caps.downloads.limits,
        }
    }

    pub(super) fn state_refusal(&self, error: &StoreError) -> Diagnostic {
        state_refusal(
            self.declared.name,
            self.declared.tool.span,
            self.caps.state.path(),
            error,
        )
    }
}

impl<F: Fs, N: Net, P: Spool> Pinning<'_, F, N, P> {
    pub(super) fn refuse(&self, code: Code, message: impl std::fmt::Display) -> Diagnostic {
        self.declared.refuse(code, message)
    }

    pub(super) fn bounds(&self) -> NetLimits {
        NetLimits {
            bytes: self.caps.limits.download_bytes.get(),
            time: self.caps.time,
        }
    }

    pub(super) fn task(&self) -> crate::progress::Task<'_> {
        self.progress.task(self.declared.name.as_str())
    }

    pub(super) fn stage_listed(
        &self,
        repository: Repository<'_>,
        worker: Option<ScopedJoinHandle<'_, (Listing, Option<Duration>)>>,
        width: usize,
    ) -> Result<PreparedPin<F::Dir>, Diagnostic> {
        let releases = match worker {
            Some(worker) => {
                let (listing, elapsed) = worker.join().map_err(|_| {
                    self.refuse(
                        Code::Fetch(FetchCode::DownloadFailed),
                        "the GitHub lookup worker stopped",
                    )
                    .help("retry the lock command")
                })?;
                if let Some(time) = elapsed {
                    self.progress.report(crate::progress::Event::Elapsed {
                        subject: self.declared.name.as_str(),
                        phase: "lookup",
                        time,
                    });
                }
                listing
            }
            None => self.task().during("lookup", || {
                repository.list(self.caps.net, self.caps.mirrors, self.bounds(), width)
            }),
        };
        self.github(repository, releases)
    }
}
