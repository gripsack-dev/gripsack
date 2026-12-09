//! Spec: docs/spec/env.md
//!
//! Download and hash up to four independent assets. Admission, diagnostics and
//! progress stay on the coordinator in the order of the validated plan.

use super::{Bring, EnvError, Fetch, FetchCaps, ResolvedTool, Sha256};
use crate::fetch::{admit_body, download, fetch_stripped, workers};
use crate::port::{Fs, Net, NetLimits, Spool};
use crate::progress::Progress;
use crate::store::{Area, StoreError, object};
use std::collections::BTreeSet;
use std::io;
use std::thread::ScopedJoinHandle;
use std::time::Duration;

type Timed<B> = (Result<B, StoreError>, Option<Duration>);

pub(super) enum Pending<'a, B> {
    Serial,
    Present,
    Failed(io::Error),
    Download(ScopedJoinHandle<'a, Timed<B>>),
}

impl<B> Pending<'_, B> {
    pub(super) fn admit<F: Fs, N: Net<Body = B>, P: Spool>(
        self,
        request: &Fetch,
        strip: u32,
        tree: &Sha256,
        caps: &FetchCaps<'_, F, N, P>,
        progress: Progress<'_>,
        subject: &str,
    ) -> Result<Sha256, StoreError> {
        let task = progress.task(subject);
        match self {
            Self::Serial => fetch_stripped(request, strip, Some(tree), caps, task),
            Self::Present => Ok(*tree),
            Self::Failed(error) => Err(error.into()),
            Self::Download(worker) => {
                let (body, elapsed) = worker
                    .join()
                    .map_err(|_| io::Error::other("download worker panicked"))?;
                if let Some(time) = elapsed {
                    progress.report(crate::progress::Event::Elapsed {
                        subject,
                        phase: "download",
                        time,
                    });
                }
                admit_body(body?, request, strip, Some(tree), caps, task)
            }
        }
    }
}

pub(super) fn visit<'a, F: Fs, N: Net, P>(
    plan: &[(&'a ResolvedTool, Bring<'a>)],
    caps: &FetchCaps<'_, F, N, P>,
    progress: Progress<'_>,
    mut visit: impl FnMut(&ResolvedTool, &Bring<'_>, Pending<'_, N::Body>) -> Result<(), EnvError>,
) -> Result<(), EnvError> {
    // Do not start downloads across a Conda or Git step which may publish one
    // of their prerequisites. A repeated tree is consumed after its first name.
    let groups = plan.chunk_by(|(_, left), (_, right)| {
        matches!((left, right), (Bring::Download(..), Bring::Download(..)))
    });
    for window in groups.flat_map(|group| group.chunks(workers::WINDOW)) {
        std::thread::scope(|scope| {
            let mut seen = BTreeSet::new();
            let workers: Vec<_> = window
                .iter()
                .map(|(_, action)| match action {
                    Bring::Download(request, _, tree, _)
                        if window.len() > 1 && seen.insert(tree) =>
                    {
                        match object::present(tree, Area::Shared, caps.home, caps.fs) {
                            Ok(true) => return Pending::Present,
                            Err(error) => return Pending::Failed(error),
                            Ok(false) => {}
                        }
                        let (net, mirrors, clock) = (caps.net, caps.mirrors, progress.clock());
                        let bounds = NetLimits {
                            bytes: caps.limits.download_bytes.get(),
                            time: caps.time,
                        };
                        let worker = workers::start(scope, move || {
                            let start = clock.map(|c| (c, c.now()));
                            let body = download::download(net, request, mirrors, bounds);
                            (body, start.map(|(c, t)| c.now().saturating_sub(t)))
                        });
                        worker.map_or(Pending::Serial, Pending::Download)
                    }
                    Bring::Download(..)
                    | Bring::Git { .. }
                    | Bring::Conda(_)
                    | Bring::Parts(..)
                    | Bring::Nothing => Pending::Serial,
                })
                .collect();
            let mut result = Ok(());
            for ((tool, action), worker) in window.iter().zip(workers) {
                if result.is_ok() {
                    result = visit(tool, action, worker);
                } else if let Pending::Download(handle) = worker {
                    // Discard its body and keep the first diagnostic.
                    drop(handle.join());
                }
            }
            result
        })?;
    }
    Ok(())
}
