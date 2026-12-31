//! Spec: docs/spec/lock.md
//!
//! A `url:` tool made of parts (#633; docs/spec/select.md): each part
//! pinned as a download, the placements decided by the kernel's
//! `parts::assemble`, the parts renamed into one tree, and that tree
//! published as any other. No command is inferred: only `bin` exposes
//! any. Under earlier refusals nothing is published.

use super::block::{manifest_digest, tree_facts};
use super::download::{Asked, Staged};
use super::job::{Job, Pinning};
use super::report::Line;
use crate::fetch::unpack::Payload;
use crate::fetch::{FetchCaps, workers};
use crate::port::{Fs, Locks, Name, Net, Spawn, Spool};
use crate::progress::Progress;
use crate::store::{StoreError, object};
use gripsack_kernel::lock as plan;
use gripsack_kernel::overlay::{self, EntryKind, OverlayClaim, OverlayError};
use gripsack_kernel::tree::Entry;
use gripsack_manifest::diag::{Code, DeclarationCode, Diagnostic, FetchCode};
use gripsack_manifest::lock::{self as lockfile, Fact, LockedTool, Trust};
use gripsack_manifest::model;
use gripsack_manifest::names::{HttpsUrl, RelPath};
use std::collections::BTreeMap;
use std::io;

/// A part that was downloaded into `staging/`.
type Part<'p, D> = (&'p RelPath, &'p HttpsUrl, Staged<D>);

pub(super) fn pin<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    job: &Job<'_, F, N, S, P, L>,
    parts: &model::Map<RelPath, HttpsUrl>,
    refusals: usize,
) -> Result<Option<(LockedTool, Line)>, Diagnostic> {
    let caps = job.caps;
    let home = caps.state.home();
    let pinning = Pinning {
        caps: job.fetch_caps(),
        path: caps.state.path(),
        declared: job.declared,
        progress: caps.progress,
    };
    let part_list: Vec<(&RelPath, &HttpsUrl)> = parts.iter().collect();
    let staged = if part_list.len() < 2 {
        one_by_one(job, &pinning, part_list)?
    } else {
        in_windows(job, &pinning, &part_list)?
    };
    let mut assembly = Assembly::new();
    for (path, url, part) in staged {
        assembly.add(job, path, url, part);
    }
    let Assembly {
        part_paths,
        part_claims: mut claims,
        relative,
        trees,
        pinned,
        unpinned,
        ..
    } = assembly;
    claims.sort_by(|a, b| {
        a.case_key
            .cmp(&b.case_key)
            .then_with(|| a.payload.cmp(&b.payload))
    });
    if let Err(err) = overlay::resolve_overlay_sorted(&claims) {
        trees
            .into_iter()
            .for_each(|tree| object::abandon(tree.staged, home, caps.fs));
        return Err(clash(job, err, &pinned));
    }
    if unpinned || trees.len() != pinned.len() {
        trees
            .into_iter()
            .for_each(|tree| object::abandon(tree.staged, home, caps.fs));
        return Err(job.state_refusal(&StoreError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            "a part path cannot be named in the store",
        ))));
    }
    let entries = placed_entries(&part_paths, relative);
    let assembled = object::assemble(trees, home, caps.fs)
        .map_err(|error| job.state_refusal(&StoreError::Io(error)))?;
    let staged = Staged {
        staged: assembled,
        entries,
        strip: 0,
        payload: Payload::Archive,
        sha256: None,
    };
    let done = if plan::publish_pin(refusals) {
        job.publish(staged)?
    } else {
        let exposed = job.exposed(&staged);
        object::abandon(staged.staged, home, caps.fs);
        exposed?;
        return Ok(None);
    };
    let mut platform = job.declared.platform(None, None, &done);
    platform.parts = pinned;
    let detail = match parts.len() {
        1 => "1 part".to_owned(),
        many => format!("{many} parts"),
    };
    let mut line = job.declared.line("", detail, &done.bin);
    line.trust = Some(Trust::MirrorTofu);
    let mut inferred = vec![Fact::Strip];
    inferred.extend(tree_facts(&done.needs));
    Ok(Some((
        job.declared
            .locked(String::new(), inferred, line.trust, platform),
        line,
    )))
}

/// Remove the parts that were staged.
fn abandon<F: Fs, N, S, P, L>(job: &Job<'_, F, N, S, P, L>, staged: Vec<Part<'_, F::Dir>>) {
    let home = job.caps.state.home();
    staged
        .into_iter()
        .for_each(|(_, _, part)| object::abandon(part.staged, home, job.caps.fs));
}

/// The parts downloaded in turn; the first refusal removes what was staged.
fn one_by_one<'p, F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    job: &Job<'_, F, N, S, P, L>,
    pinning: &Pinning<'_, F, N, P>,
    part_list: Vec<(&'p RelPath, &'p HttpsUrl)>,
) -> Result<Vec<Part<'p, F::Dir>>, Diagnostic> {
    let mut staged = Vec::new();
    for (path, url) in part_list {
        let asked = Asked::direct(job.caps.downloads.mirrors, url.as_str());
        match pinning.download(&asked) {
            Ok(part) => staged.push((path, url, part)),
            Err(diagnostic) => {
                abandon(job, staged);
                return Err(diagnostic);
            }
        }
    }
    Ok(staged)
}

/// The parts downloaded a window at a time. A window is joined whole; the
/// first refusal in order of path removes every staged part.
fn in_windows<'p, F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    job: &Job<'_, F, N, S, P, L>,
    pinning: &Pinning<'_, F, N, P>,
    part_list: &[(&'p RelPath, &'p HttpsUrl)],
) -> Result<Vec<Part<'p, F::Dir>>, Diagnostic> {
    let home = job.caps.state.home();
    let mut staged = Vec::new();
    let mut first_err: Option<Diagnostic> = None;
    for window in part_list.chunks(workers::WINDOW) {
        for (path, url, res) in download_window(job, pinning, window) {
            match res {
                Ok(part) if first_err.is_none() => staged.push((path, url, part)),
                Ok(part) => object::abandon(part.staged, home, job.caps.fs),
                Err(diag) if first_err.is_none() => first_err = Some(diag),
                Err(_) => {}
            }
        }
        if let Some(diagnostic) = first_err {
            abandon(job, staged);
            return Err(diagnostic);
        }
    }
    Ok(staged)
}

/// What one part of a window came to.
type Downloaded<'p, D> = (&'p RelPath, &'p HttpsUrl, Result<Staged<D>, Diagnostic>);

/// One worker per part, joined in order. A part whose thread the OS declines
/// is downloaded here when its turn comes.
fn download_window<'p, F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    job: &Job<'_, F, N, S, P, L>,
    pinning: &Pinning<'_, F, N, P>,
    window: &[(&'p RelPath, &'p HttpsUrl)],
) -> Vec<Downloaded<'p, F::Dir>> {
    let caps = job.caps;
    let (fs, net, spool, home, mirrors) = (
        caps.fs,
        caps.net,
        caps.spool,
        caps.state.home(),
        caps.downloads.mirrors,
    );
    let (time, limits, state_path, declared) = (
        caps.downloads.time,
        caps.downloads.limits,
        caps.state.path(),
        job.declared,
    );
    std::thread::scope(|scope| {
        let handles: Vec<_> = window
            .iter()
            .map(|&(path, url)| {
                let asked = Asked::direct(mirrors, url.as_str());
                let worker = workers::start(scope, move || {
                    let local_pin = Pinning {
                        caps: FetchCaps {
                            fs,
                            net,
                            spool,
                            home,
                            mirrors,
                            time,
                            limits,
                        },
                        path: state_path,
                        declared,
                        progress: Progress::default(),
                    };
                    local_pin.download(&asked)
                });
                (path, url, worker)
            })
            .collect();
        handles
            .into_iter()
            .map(|(path, url, handle)| {
                let res = match handle {
                    Ok(join) => join.join().unwrap_or_else(|_| {
                        Err(job.refuse(
                            Code::Fetch(FetchCode::DownloadFailed),
                            "a part download worker panicked",
                        ))
                    }),
                    Err(_) => {
                        let asked = Asked::direct(mirrors, url.as_str());
                        pinning.download(&asked)
                    }
                };
                (path, url, res)
            })
            .collect()
    })
}

/// The staged parts as the kernel places them and as the lock pins them.
struct Assembly<D> {
    part_paths: Vec<Vec<Vec<u8>>>,
    /// Names are interned for the kernel.
    part_ids: BTreeMap<Vec<u8>, u32>,
    part_claims: Vec<OverlayClaim>,
    relative: Vec<Vec<Option<Entry>>>,
    trees: Vec<object::PartTree<D>>,
    pinned: Vec<lockfile::Part>,
    /// A part has no digest or no strip to record.
    unpinned: bool,
}

impl<D> Assembly<D> {
    fn new() -> Self {
        Self {
            part_paths: Vec::new(),
            part_ids: BTreeMap::new(),
            part_claims: Vec::new(),
            relative: Vec::new(),
            trees: Vec::new(),
            pinned: Vec::new(),
            unpinned: false,
        }
    }

    fn intern(&mut self, bytes: Vec<u8>) -> u32 {
        if let Some(&id) = self.part_ids.get(&bytes) {
            return id;
        }
        let id = u32::try_from(self.part_ids.len()).unwrap_or(u32::MAX);
        self.part_ids.insert(bytes, id);
        id
    }

    /// Take one part in. A part whose path cannot be named is removed.
    fn add<F: Fs<Dir = D>, N, S, P, L>(
        &mut self,
        job: &Job<'_, F, N, S, P, L>,
        path: &RelPath,
        url: &HttpsUrl,
        part: Staged<D>,
    ) {
        let components: Vec<Vec<u8>> = path
            .as_str()
            .split('/')
            .map(|component| component.as_bytes().to_vec())
            .collect();
        let entries = entries_below(part.payload, part.strip, part.entries);
        let exact: Vec<u32> = components
            .iter()
            .cloned()
            .map(|bytes| self.intern(bytes))
            .collect();
        let folded: Vec<u32> = components
            .iter()
            .map(|bytes| self.intern(bytes.to_ascii_lowercase()))
            .collect();
        let payload = u32::try_from(self.part_paths.len()).unwrap_or(u32::MAX);
        self.part_paths.push(components);
        self.part_claims.push(OverlayClaim {
            path: exact,
            case_key: folded,
            layer: 0,
            kind: EntryKind::Part,
            payload,
        });
        self.relative.push(entries);
        let names: Result<Vec<Name>, _> = path.as_str().split('/').map(Name::new).collect();
        match names {
            Ok(names) => self.trees.push(object::PartTree {
                staged: part.staged,
                path: names,
                bare: matches!(part.payload, Payload::Bare),
            }),
            Err(_) => object::abandon(part.staged, job.caps.state.home(), job.caps.fs),
        }
        // A download always records its digest; strip is 0 or 1.
        match (part.sha256, u32::try_from(part.strip)) {
            (Some(sha256), Ok(strip)) => self.pinned.push(lockfile::Part {
                path: path.clone(),
                url: url.clone(),
                sha256: manifest_digest(sha256),
                strip,
            }),
            (None, _) | (_, Err(_)) => self.unpinned = true,
        }
    }
}

/// A part's entries below its root after `strip`; a bare file is one entry,
/// at the part's path itself.
fn entries_below(payload: Payload, strip: usize, entries: Vec<Entry>) -> Vec<Option<Entry>> {
    match payload {
        Payload::Bare => entries
            .into_iter()
            .take(1)
            .map(|entry| {
                Some(Entry {
                    path: Vec::new(),
                    kind: entry.kind,
                })
            })
            .collect(),
        Payload::Archive => entries
            .into_iter()
            .filter_map(|entry| {
                let below: Vec<Vec<u8>> = entry.path.into_iter().skip(strip).collect();
                (!below.is_empty()).then_some(Some(Entry {
                    path: below,
                    kind: entry.kind,
                }))
            })
            .collect(),
    }
}

/// Entry `k` of part `i` lies at part `i`'s path followed by its own.
fn placed_entries(part_paths: &[Vec<Vec<u8>>], relative: Vec<Vec<Option<Entry>>>) -> Vec<Entry> {
    let mut entries = Vec::new();
    for (part_path, part_entries) in part_paths.iter().zip(relative) {
        for entry in part_entries.into_iter().flatten() {
            let mut path = part_path.clone();
            path.extend(entry.path);
            entries.push(Entry {
                path,
                kind: entry.kind,
            });
        }
    }
    entries
}

/// Two parts that cannot lie in one tree.
fn clash<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    job: &Job<'_, F, N, S, P, L>,
    error: OverlayError,
    pinned: &[lockfile::Part],
) -> Diagnostic {
    let (i, j) = match error {
        OverlayError::PathClash { first, second } => (
            usize::try_from(first).unwrap_or(usize::MAX),
            usize::try_from(second).unwrap_or(usize::MAX),
        ),
        OverlayError::HiddenLeaf { leaf, rule } => (
            usize::try_from(rule).unwrap_or(usize::MAX),
            usize::try_from(leaf).unwrap_or(usize::MAX),
        ),
    };
    let path = |index: usize| {
        pinned
            .get(index)
            .map(|part| part.path.as_str().to_owned())
            .unwrap_or_default()
    };
    job.refuse(
        Code::Declaration(DeclarationCode::DestinationClash),
        format!(
            "the parts `{}` and `{}` cannot share one tree",
            path(i),
            path(j)
        ),
    )
    .help("give each part a path of its own, beside the others")
}
