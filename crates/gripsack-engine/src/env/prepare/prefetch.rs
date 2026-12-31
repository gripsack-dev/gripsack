//! Spec: docs/spec/env.md
//!
//! Download, unpack, hash, and harden up to four independent assets in
//! parallel (`#860`). Sealing and publication into `store/`, diagnostics and
//! progress stay on the coordinator in the exact order of the validated plan
//! (so a failure on an earlier tool never publishes a later tool out of order).

use super::{Bring, EnvError, Fetch, FetchCaps, ResolvedTool, Sha256};
use crate::fetch::{download, fetch_stripped, prepare_body, workers};
use crate::port::{Fs, Net, NetLimits, Spool};
use crate::progress::{Event, Progress};
use crate::store::{Area, StoreError, object};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::io;
use std::thread::{Scope, ScopedJoinHandle};
use std::time::Duration;

type TimedPrepared<D> = (
    Result<(object::Staged<D>, Sha256), StoreError>,
    Vec<(&'static str, Duration)>,
);

pub(super) enum Pending<'a, D> {
    Serial,
    Present,
    Failed(io::Error),
    Prepared(ScopedJoinHandle<'a, TimedPrepared<D>>),
}

impl<D> Pending<'_, D> {
    pub(super) fn admit<F: Fs<Dir = D>, N: Net, P: Spool>(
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
            Self::Prepared(worker) => {
                let (prepared, times) = worker
                    .join()
                    .map_err(|_| io::Error::other("download worker panicked"))?;
                for (phase, time) in times {
                    progress.report(Event::Elapsed {
                        subject,
                        phase,
                        time,
                    });
                }
                let (staged, digest) = prepared?;
                let sealed = object::seal_hardened(staged, digest);
                object::publish(sealed, Area::Shared, caps.home, caps.fs)
            }
        }
    }
}

pub(super) fn visit<'a, F: Fs, N: Net, P: Spool>(
    plan: &[(&'a ResolvedTool, Bring<'a>)],
    caps: &FetchCaps<'_, F, N, P>,
    progress: Progress<'_>,
    mut visit: impl FnMut(&ResolvedTool, &Bring<'_>, Pending<'_, F::Dir>) -> Result<(), EnvError>,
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
                    Bring::Download(request, strip, tree, _)
                        if window.len() > 1 && seen.insert(tree) =>
                    {
                        start(scope, request, *strip, tree, caps, progress)
                    }
                    Bring::Download(..)
                    | Bring::Git { .. }
                    | Bring::Conda(_)
                    | Bring::Parts(..)
                    | Bring::Directory { .. }
                    | Bring::Nothing => Pending::Serial,
                })
                .collect();
            let mut result = Ok(());
            for ((tool, action), worker) in window.iter().zip(workers) {
                if result.is_ok() {
                    result = visit(tool, action, worker);
                } else {
                    discard(worker, caps);
                }
            }
            result
        })?;
    }
    Ok(())
}

/// A worker preparing one download, unless the store already holds its tree.
/// With no thread to be had, the coordinator does it in its turn.
fn start<'s, 'env: 's, F: Fs, N: Net, P: Spool>(
    scope: &'s Scope<'s, 'env>,
    request: &'env Fetch,
    strip: u32,
    tree: &'env Sha256,
    caps: &'env FetchCaps<'_, F, N, P>,
    progress: Progress<'env>,
) -> Pending<'s, F::Dir> {
    match object::present(tree, Area::Shared, caps.home, caps.fs) {
        Ok(true) => return Pending::Present,
        Err(error) => return Pending::Failed(error),
        Ok(false) => {}
    }
    let clock = progress.clock();
    let bounds = NetLimits {
        bytes: caps.limits.download_bytes.get(),
        time: caps.time,
    };
    let worker = workers::start(scope, move || {
        let times = RefCell::new(Vec::new());
        let observe = |event: Event<'_>| {
            if let Event::Elapsed { phase, time, .. } = event {
                times.borrow_mut().push((phase, time));
            }
        };
        let local = Progress::new(&observe, clock);
        let task = local.task("");
        let body = task.during("download", || {
            download::download(caps.net, request, caps.mirrors, bounds)
        });
        let prepared =
            body.and_then(|body| prepare_body(body, request, strip, Some(tree), caps, task));
        (prepared, times.into_inner())
    });
    worker.map_or(Pending::Serial, Pending::Prepared)
}

/// What a worker staged for a tool that will not be admitted goes.
fn discard<F: Fs, N, P>(pending: Pending<'_, F::Dir>, caps: &FetchCaps<'_, F, N, P>) {
    if let Pending::Prepared(handle) = pending
        && let Ok((Ok((staged, _)), _)) = handle.join()
    {
        object::abandon(staged, caps.home, caps.fs);
    }
}
