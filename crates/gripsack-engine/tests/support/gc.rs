//! Spec: docs/spec/gc.md
//!
//! `grip gc` over a home of `support::deploy`: recover under the lifecycle
//! lock, then collect; objects and root files written by hand; and the
//! check every state directory must pass at any moment of a collection.
use super::deploy::*;
use gripsack_engine::deploy::interpret::{Kind, Record};
use gripsack_engine::deploy::{lifecycle, recover};
use gripsack_engine::gc::{self, GcCaps, GcError, GcReport};
use gripsack_engine::port::{Fs, FsRead, MemFs, MemLocks, MemSpawn, Permissions};
use gripsack_engine::store::{Area, Sha256, object, tree};
use std::io;
use std::path::Path;

/// `grip gc` with `keep`: recover, then collect. `roots` are the locks of
/// the process roots, which a test holds to keep one live.
pub fn collect_with(fs: &MemFs, keep: usize, roots: &MemLocks) -> Result<GcReport, GcError> {
    let state = state(fs)?;
    let host = host();
    let spawn = MemSpawn::new();
    let caps = caps(fs, &spawn, &state, &host);
    let locks = MemLocks::new();
    let held = lifecycle(&locks)?;
    let (settled, _) = recover(&held, &locks, &caps)?;
    gc::collect(
        &settled,
        keep,
        &GcCaps {
            fs,
            state: &state,
            locks: &locks,
            roots,
        },
    )
}

pub fn collect(fs: &MemFs, keep: usize) -> Result<GcReport, GcError> {
    collect_with(fs, keep, &MemLocks::new())
}

/// `grip gc --dry-run`.
pub fn preview(fs: &MemFs, keep: usize) -> Result<GcReport, GcError> {
    gc::preview(
        keep,
        fs,
        Path::new(STATE),
        &MemLocks::new(),
        &MemLocks::new(),
    )
}

/// A collection's failure as the explorer wants it.
pub fn gc_io(fs: &MemFs, error: GcError) -> io::Error {
    match error {
        GcError::Io(error) => error,
        GcError::Deploy(error) => io(fs, error),
        other if fs.crashed() => fs
            .root()
            .err()
            .unwrap_or_else(|| io::Error::other(other.to_string())),
        other => io::Error::other(other.to_string()),
    }
}

fn root_name(area: Area) -> &'static str {
    match area {
        Area::Shared => "store",
        Area::Private => "private",
    }
}

/// Publish `bytes` as the object of one file `leaf` under `area`.
pub fn publish(fs: &MemFs, area: Area, leaf: &str, bytes: &[u8]) -> Sha256 {
    let state = state(fs).unwrap();
    object::put_file(
        &name(leaf),
        bytes,
        Permissions::new(0o644),
        area,
        state.home(),
        fs,
    )
    .unwrap()
}

/// Make the directories of `path` and a link there to `target`.
pub fn link(fs: &MemFs, path: &str, target: &str) {
    let (parent, leaf) = path.rsplit_once('/').unwrap();
    let mut at = fs.root().unwrap();
    for part in parent.split('/').filter(|part| !part.is_empty()) {
        match fs.create_dir(&at, &name(part), Permissions::new(0o700)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => panic!("{error}"),
        }
        at = fs.open_dir(&at, &name(part)).unwrap();
    }
    fs.symlink(&at, &name(leaf), Path::new(target)).unwrap();
}

/// Whether either root holds `digest`.
pub fn held(fs: &MemFs, digest: &Sha256) -> bool {
    [Area::Shared, Area::Private]
        .iter()
        .any(|area| found(fs, &format!("{STATE}/{}/{digest}", root_name(*area))) == Found::Dir)
}

/// Write the root file `roots/KIND/NAME`.
pub fn root(fs: &MemFs, kind: &str, file: &str, text: &str) {
    write(
        fs,
        &format!("{STATE}/roots/{kind}/{file}"),
        text.as_bytes(),
        0o600,
    );
}

/// Write a record of `roots/displaced/` for `object`, as converge does.
pub fn record(fs: &MemFs, destination: &str, object: Sha256) -> String {
    let record = Record {
        destination: destination.to_owned(),
        object,
        perm: 0o644,
        generation: 1,
        kind: Kind::Unrestored,
        inside: Vec::new(),
    };
    let file = record.name().unwrap();
    let path = format!(
        "{STATE}/roots/displaced/{}",
        file.as_os_str().to_string_lossy()
    );
    write(fs, &path, &serde_json::to_vec(&record).unwrap(), 0o600);
    path
}

/// What a collection may never leave: under each root, a name that is a
/// digest holds the tree of that digest (or is a name `stage_beside`
/// gives, on its way in), and every generation has its manifest.
pub fn whole(fs: &MemFs) -> Result<(), String> {
    for area in [Area::Shared, Area::Private] {
        let root = format!("{STATE}/{}", root_name(area));
        for entry in names(fs, &root) {
            if entry.starts_with(".staged-") {
                continue;
            }
            let digest =
                Sha256::from_hex(&entry).ok_or(format!("{root}/{entry} is not a digest"))?;
            let dir = dir(fs, &format!("{root}/{entry}")).map_err(|error| error.to_string())?;
            let actual = tree::digest(fs, &dir).map_err(|error| error.to_string())?;
            if actual != digest {
                return Err(format!("{root}/{entry} holds the tree {actual}"));
            }
        }
    }
    for entry in names(fs, &format!("{STATE}/generations")) {
        if entry.parse::<u64>().is_err() {
            continue;
        }
        let manifest = format!("{STATE}/generations/{entry}/manifest");
        if !matches!(found(fs, &manifest), Found::File(..)) {
            return Err(format!("generation {entry} has no manifest"));
        }
    }
    Ok(())
}

/// `grip sync` of the environment `env` of the project at `workspace`,
/// whose `gripsack.toml` is `support::env::MANIFEST`, into the state
/// directory of `support::deploy`.
pub fn sync(fs: &MemFs, workspace: &str, env: Option<&str>) -> gripsack_engine::env::Prepared {
    use super::env::{MANIFEST, archive, resolved, url};
    use gripsack_engine::env::{Downloads, SyncCaps};
    use gripsack_engine::fetch::conda::helper::HelperProcess;
    use gripsack_engine::fetch::limits::FetchLimits;
    use gripsack_engine::port::{MemNet, MemSpool, NetSettings};
    write(
        fs,
        &format!("{workspace}/gripsack.toml"),
        MANIFEST.as_bytes(),
        0o644,
    );
    let state = state(fs).unwrap();
    let net = MemNet::new()
        .serve(&url("tool"), archive("tool"))
        .serve(&url("gcc"), archive("gcc"));
    let (spool, locks, spawn, helper) = (
        MemSpool::new(),
        MemLocks::new(),
        MemSpawn::new(),
        MemSpawn::new(),
    );
    let host = gripsack_engine::port::Host::default();
    let network = NetSettings::default();
    let caps = SyncCaps {
        progress: Default::default(),
        fs,
        net: &net,
        spool: &spool,
        locks: &locks,
        spawn: &spawn,
        helper: HelperProcess(&helper),
        host: &host,
        network: &network,
        state: &state,
        workspace: Path::new(workspace),
        downloads: Downloads {
            mirrors: &[],
            limits: FetchLimits::default(),
            time: std::time::Duration::from_secs(60),
        },
    };
    gripsack_engine::env::sync(&resolved(env), &caps).unwrap()
}
