//! Spec: docs/spec/architecture.md
//!
//! One suite per port, run against the fake and the real adapter: the
//! semantics of every operation must agree, or a driver tested against the
//! fakes would be tested against a different world. The runs against the
//! fakes are in `gripsack-engine`.

use gripsack_engine::port::conformance;
use gripsack_host::clock::MonotonicClock;
use gripsack_host::fs::RealFs;
use gripsack_host::locks::FlockLocks;
use gripsack_host::net::spool::TempSpool;

fn authority() -> gripsack_host::authority::Authority {
    gripsack_host::authority::Authority::acquire().unwrap()
}

/// The real filesystem below `root`.
fn real_fs(root: &std::path::Path) -> RealFs {
    RealFs::new(&authority().files().at(root).unwrap())
}

#[test]
fn real_fs_meets_the_suite() {
    let home = tempfile::tempdir().unwrap();
    conformance::fs(&real_fs(home.path()));
}

#[test]
fn monotonic_clock_meets_the_suite() {
    conformance::clock(&MonotonicClock::from_cap(
        tauten::cap::MonotonicClock::system(),
    ));
}

#[test]
fn tauten_durable_publish_and_shared_clock_conform() {
    use std::time::Duration;
    use tauten::durable::{FailPoint, FakeFs, PublishStorage, SharedManualClock, publish_atomic};

    let clock = SharedManualClock::at_secs(1_700_000_000);
    let borrowed = &clock;
    let t0 = borrowed.now();
    clock.advance(Duration::from_secs(42));
    assert_eq!(
        borrowed.now().duration_since(t0).unwrap(),
        Duration::from_secs(42)
    );

    let fs = FakeFs::new();
    publish_atomic(&fs, "manifest.tmp", "manifest", b"{\"format\":1}").unwrap();
    assert_eq!(fs.verify_publish_conformance(true), Ok(()));
    assert_eq!(fs.read("manifest").unwrap(), b"{\"format\":1}");

    for point in [
        FailPoint::WriteTemp,
        FailPoint::SyncTemp,
        FailPoint::Rename,
        FailPoint::SyncDir,
    ] {
        let faulty = FakeFs::new();
        faulty.fail_next(point);
        assert!(publish_atomic(&faulty, "a.tmp", "a", b"bytes").is_err());
        assert_eq!(faulty.verify_publish_conformance(false), Ok(()));
    }
}

#[test]
fn host_facts_meet_the_suite() {
    let _alone = SPAWNING.lock().unwrap();
    conformance::host(&gripsack_host::host::host_facts(&authority()));
}

/// A child between `fork` and `exec` holds a copy of every descriptor of
/// this process, a lock's included, so the lock suite does not run while
/// another test of this binary spawns.
static SPAWNING: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn flock_locks_meet_the_suite() {
    let _alone = SPAWNING.lock().unwrap();
    let home = tempfile::tempdir().unwrap();
    conformance::locks(&FlockLocks::new(
        authority().tree(),
        home.path().join("locks"),
    ));
}

#[test]
fn real_spawn_meets_the_suite() {
    let _alone = SPAWNING.lock().unwrap();
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().canonicalize().unwrap();
    conformance::spawn(
        &gripsack_host::proc::RealSpawn::new(authority().processes(), Default::default()),
        &dir,
    );
}

#[test]
fn temp_spool_meets_the_suite() {
    conformance::spool(&TempSpool);
}

/// The same cases on tmpfs, where the image provides one at `/dev/shm`.
#[test]
fn real_fs_meets_the_suite_on_tmpfs() {
    const TMPFS_MAGIC: u64 = 0x0102_1994;
    let shm = std::path::Path::new("/dev/shm");
    let tmpfs = rustix::fs::statfs(shm).is_ok_and(|stat| stat.f_type as u64 == TMPFS_MAGIC);
    if !tmpfs {
        eprintln!("skipped: /dev/shm is not a tmpfs here");
        return;
    }
    let home = tempfile::tempdir_in(shm).unwrap();
    conformance::fs(&real_fs(home.path()));
}

/// The umask belongs to the process: the two tests that change it take
/// turns, and no child is spawned meanwhile.
static UMASK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Run `body` once under each umask, on a fresh directory that holds the
/// state directory `state`.
fn under_each_umask(body: impl Fn(&RealFs, &std::path::Path)) {
    under_each_umask_in(&std::env::temp_dir(), body);
}

/// The same, with the fresh directories made in `base`, so that a case runs
/// on the filesystem that holds it.
fn under_each_umask_in(base: &std::path::Path, body: impl Fn(&RealFs, &std::path::Path)) {
    use rustix::fs::Mode;
    let _turn = UMASK.lock().unwrap();
    let _alone = SPAWNING.lock().unwrap();
    for mask in [0o000, 0o022, 0o077] {
        let parent = tempfile::tempdir_in(base).unwrap();
        let before = rustix::process::umask(Mode::from_raw_mode(mask));
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            body(&real_fs(parent.path()), &parent.path().join("state"));
        }));
        rustix::process::umask(before);
        writable(parent.path());
        if let Err(panic) = outcome {
            eprintln!("under umask {mask:03o}");
            std::panic::resume_unwind(panic);
        }
    }
}

/// Give the owner every directory back, so the temporary one can go.
fn writable(dir: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            writable(&entry.path());
        }
    }
}

fn mode(path: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::symlink_metadata(path)
        .unwrap()
        .permissions()
        .mode()
        & 0o7777
}

/// One ustar entry: a regular file with these permission bits.
fn ustar(path: &str, bits: u32, bytes: &[u8]) -> Vec<u8> {
    let mut header = [0u8; 512];
    let field = |header: &mut [u8; 512], at: usize, text: &str| {
        header[at..at + text.len()].copy_from_slice(text.as_bytes());
    };
    field(&mut header, 0, path);
    field(&mut header, 100, &format!("{bits:07o}"));
    field(&mut header, 108, &format!("{:07o}", 0));
    field(&mut header, 116, &format!("{:07o}", 0));
    field(&mut header, 124, &format!("{:011o}", bytes.len()));
    field(&mut header, 136, &format!("{:011o}", 0));
    field(&mut header, 148, &" ".repeat(8));
    field(&mut header, 156, "0");
    field(&mut header, 257, "ustar\u{0}00");
    let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
    field(&mut header, 148, &format!("{sum:06o}\u{0} "));
    let mut entry = header.to_vec();
    entry.extend_from_slice(bytes);
    entry.resize(entry.len().next_multiple_of(512), 0);
    entry
}

// claim: STORE-10
#[test]
fn store_modes_and_names() {
    use gripsack_engine::fetch::download::Fetch;
    use gripsack_engine::fetch::{FetchCaps, fetch};
    use gripsack_engine::port::{FsRead, MemNet, MemSpool, Name, Permissions};
    use gripsack_engine::store::{Area, Sha256, object, open_home};

    under_each_umask(|fs, state| {
        let home = open_home(fs, &fs.root().unwrap(), &Name::new("state").unwrap()).unwrap();
        let store = state.join("store");

        // A file of the workspace: `store/DIGEST/NAME`, the name being the
        // final component of where it is deployed, and two kinds.
        let put = |name: &str, bits: u32| {
            let name = Name::new(name).unwrap();
            object::put_file(
                &name,
                b"glyphs",
                Permissions::new(bits),
                Area::Shared,
                &home,
                fs,
            )
            .unwrap()
        };
        let plain = put("Mono.ttf", 0o644);
        assert_eq!(put("Mono.ttf", 0o664), plain);
        assert_eq!(put("Mono.ttf", 0o600), plain);
        let executable = put("Mono.ttf", 0o755);
        assert_eq!(put("Mono.ttf", 0o700), executable);
        assert_eq!(put("Mono.ttf", 0o001), executable);
        assert_ne!(plain, executable);
        assert_ne!(put("Sans.ttf", 0o644), plain);
        let file = store.join(plain.to_string()).join("Mono.ttf");
        assert_eq!(std::fs::read(&file).unwrap(), b"glyphs");
        assert_eq!(mode(&file), 0o444);
        assert_eq!(mode(file.parent().unwrap()), 0o555);
        assert_eq!(
            mode(&store.join(executable.to_string()).join("Mono.ttf")),
            0o555
        );

        // An archive, whatever it says: private, open to all, setuid.
        let mut body = ustar("bin/tool", 0o4711, b"tool");
        body.extend(ustar("bin/helper", 0o777, b"helper"));
        body.extend(ustar("etc/secret", 0o600, b"secret"));
        body.extend(ustar("etc/open", 0o666, b"open"));
        body.extend([0; 1024]);
        let url = "https://h.test/tool.tar";
        let caps = FetchCaps {
            fs,
            net: &MemNet::new().serve(url, body.as_slice()),
            spool: &MemSpool::new(),
            home: &home,
            limits: Default::default(),
            time: std::time::Duration::from_secs(1),
            mirrors: &[],
        };
        let tree = fetch(&Fetch::direct(url, Sha256::of(&body)), None, &caps).unwrap();
        let root = store.join(tree.to_string());
        for (path, bits) in [
            ("", 0o555),
            ("bin", 0o555),
            ("bin/tool", 0o555),
            ("bin/helper", 0o555),
            ("etc", 0o555),
            ("etc/secret", 0o444),
            ("etc/open", 0o444),
        ] {
            assert_eq!(mode(&root.join(path)), bits, "{path}");
        }
        assert!(object::verify(&tree, Area::Shared, &home, fs).unwrap());
        assert!(
            std::fs::read_dir(state.join("staging"))
                .unwrap()
                .next()
                .is_none()
        );
    });
}

// claim: STORE-11
#[test]
fn state_modes() {
    use gripsack_engine::env::{EnvError, open_state};
    use gripsack_engine::port::{FsRead, Locks, Name, Permissions};
    use gripsack_engine::store::{Area, StoreError, object, private_dir, shared_dir};
    use std::os::unix::fs::PermissionsExt;

    const SHARED: [&str; 3] = ["", "store", "generations"];
    const PRIVATE: [&str; 6] = [
        "private",
        "staging",
        "envs",
        "roots",
        "roots/processes",
        "locks",
    ];
    let name = |text: &str| Name::new(text).unwrap();
    let chmod = |path: &std::path::Path, bits: u32| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits)).unwrap();
    };

    under_each_umask(|fs, state| {
        let open = || open_state(fs, std::path::Path::new("/state"));
        let opened = open().unwrap();
        let home = opened.home();
        for dir in SHARED {
            assert_eq!(mode(&state.join(dir)), 0o711, "{dir}");
        }
        for dir in PRIVATE {
            assert_eq!(mode(&state.join(dir)), 0o700, "{dir}");
        }

        // A generation is passed through like the store: its `home/`,
        // `root/` and `bin/` with their directories. Its `session/` is not.
        let generations = shared_dir(
            fs,
            &fs.open_dir(&fs.root().unwrap(), &name("state")).unwrap(),
            &name("generations"),
        )
        .unwrap();
        let generation = shared_dir(fs, &generations, &name("1")).unwrap();
        for tree in ["home", "root", "bin"] {
            let top = shared_dir(fs, &generation, &name(tree)).unwrap();
            shared_dir(fs, &top, &name(".config")).unwrap();
            for dir in [tree.to_owned(), format!("{tree}/.config")] {
                assert_eq!(
                    mode(&state.join("generations/1").join(&dir)),
                    0o711,
                    "{dir}"
                );
            }
        }
        assert_eq!(mode(&state.join("generations/1")), 0o711);
        private_dir(fs, &generation, &name("session")).unwrap();
        assert_eq!(mode(&state.join("generations/1/session")), 0o700);

        // A file outside an object is its owner's: a lock, also in a
        // directory the adapter has to make itself.
        for dir in ["locks", "roots/processes"] {
            let dir = state.join(dir);
            drop(
                FlockLocks::new(authority().tree(), &dir)
                    .exclusive(&name("held"))
                    .unwrap(),
            );
            assert_eq!(mode(&dir.join("held")), 0o600);
            assert_eq!(mode(&dir), 0o700);
            std::fs::remove_file(dir.join("held")).unwrap();
        }
        std::fs::remove_dir(state.join("locks")).unwrap();
        drop(
            FlockLocks::new(authority().tree(), state.join("locks"))
                .shared(&name("store"))
                .unwrap(),
        );
        assert_eq!(mode(&state.join("locks")), 0o700);
        assert_eq!(mode(&state.join("locks/store")), 0o600);

        // What was read from a destination is kept under `private/`, sealed
        // like any object, and `store/` does not get it.
        let secret = name("id_ed25519");
        let put = |area| {
            object::put_file(&secret, b"key", Permissions::new(0o600), area, home, fs).unwrap()
        };
        let kept = put(Area::Private);
        let file = state
            .join("private")
            .join(kept.to_string())
            .join("id_ed25519");
        assert_eq!(std::fs::read(&file).unwrap(), b"key");
        assert_eq!(mode(&file), 0o444);
        assert_eq!(mode(file.parent().unwrap()), 0o555);
        assert!(object::verify(&kept, Area::Private, home, fs).unwrap());
        assert!(!object::present(&kept, Area::Shared, home, fs).unwrap());
        assert!(
            std::fs::read_dir(state.join("store"))
                .unwrap()
                .next()
                .is_none()
        );
        assert_eq!(put(Area::Shared), kept);
        assert!(state.join("store").join(kept.to_string()).is_dir());
        assert_eq!(mode(&state.join("private")), 0o700);

        // The mode of a state directory that exists is its owner's: closed,
        // open to read, or as it was made. None is changed.
        for theirs in [0o700, 0o710, 0o701, 0o750, 0o755, 0o711] {
            chmod(state, theirs);
            open().unwrap();
            assert_eq!(mode(state), theirs);
        }

        // Group or others writing where `current` and the objects are.
        for dir in SHARED {
            let dir = state.join(dir);
            for open_to in [0o731, 0o713, 0o775, 0o757, 0o777, 0o720, 0o702] {
                chmod(&dir, open_to);
                let refused = open().unwrap_err();
                assert_eq!(refused.code(), Some("E0509"), "{dir:?} {open_to:o}");
                assert!(
                    matches!(refused, EnvError::State(StoreError::StateWritable { .. })),
                    "{refused:?}"
                );
                assert!(refused.to_string().contains("chmod go-w"), "{refused}");
                assert_eq!(mode(&dir), open_to);
            }
            chmod(&dir, 0o711);
            open().unwrap();
        }

        // Any bit of theirs on a directory that is its owner's alone.
        for dir in PRIVATE {
            let dir = state.join(dir);
            for open_to in [
                0o710, 0o701, 0o740, 0o704, 0o720, 0o702, 0o711, 0o755, 0o777,
            ] {
                chmod(&dir, open_to);
                let refused = open().unwrap_err();
                assert_eq!(refused.code(), Some("E0509"), "{dir:?} {open_to:o}");
                assert!(
                    matches!(refused, EnvError::State(StoreError::StateNotPrivate { .. })),
                    "{refused:?}"
                );
                assert!(refused.to_string().contains("chmod 700"), "{refused}");
                assert_eq!(mode(&dir), open_to);
            }
            chmod(&dir, 0o700);
            open().unwrap();
        }

        // A directory made by hand before the first use keeps its mode too,
        // and what is made in it has the modes above.
        let by_hand = state.with_file_name("by-hand");
        std::fs::create_dir(&by_hand).unwrap();
        chmod(&by_hand, 0o755);
        open_state(fs, std::path::Path::new("/by-hand")).unwrap();
        assert_eq!(mode(&by_hand), 0o755);
        assert_eq!(mode(&by_hand.join("store")), 0o711);
        assert_eq!(mode(&by_hand.join("private")), 0o700);
    });
}

/// `DEP-8`: the deploy interpreter's port calls. `Recorder` stands between
/// the interpreter and a filesystem and writes down every call with the
/// names it gives, so the same deployments can be run on `MemFs` and on
/// `RealFs` and their calls compared.
mod commands {
    use gripsack_engine::deploy::generation::{self, Generation, Mode, Slot};
    use gripsack_engine::deploy::stage::{Body, Publish};
    use gripsack_engine::deploy::{
        self, Applied, Consent, DeployCaps, Planned, lifecycle, observe, recover,
    };
    use gripsack_engine::env::open_state;
    use gripsack_engine::port::{
        Fs, FsRead, Host, MemFs, MemLocks, MemSpawn, Metadata, Name, Permissions,
    };
    use gripsack_engine::store::Area;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    /// One port call: the method and the names it was given.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Call(pub &'static str, pub Vec<String>);

    pub struct Recorder<'a, F> {
        fs: &'a F,
        calls: Mutex<Vec<Call>>,
        // The second run gets the first run's entropy, not different input
        // hidden by normalizing names out of the call trace.
        replay: Option<&'a [u64]>,
        nonces: Mutex<Vec<u64>>,
    }

    impl<'a, F> Recorder<'a, F> {
        fn new(fs: &'a F, replay: Option<&'a [u64]>) -> Self {
            Self {
                fs,
                calls: Mutex::default(),
                replay,
                nonces: Mutex::default(),
            }
        }

        fn note(&self, method: &'static str, names: &[&Name]) {
            let names = names
                .iter()
                .map(|name| name.as_os_str().to_string_lossy().into_owned())
                .collect();
            self.calls.lock().unwrap().push(Call(method, names));
        }

        pub fn take(&self) -> Vec<Call> {
            std::mem::take(&mut *self.calls.lock().unwrap())
        }
    }

    impl<F: FsRead> FsRead for Recorder<'_, F> {
        type Dir = F::Dir;
        type File = F::File;

        fn root(&self) -> io::Result<F::Dir> {
            self.note("root", &[]);
            self.fs.root()
        }
        fn open_dir(&self, parent: &F::Dir, name: &Name) -> io::Result<F::Dir> {
            self.note("open_dir", &[name]);
            self.fs.open_dir(parent, name)
        }
        fn open_file_with_metadata(
            &self,
            parent: &F::Dir,
            name: &Name,
        ) -> io::Result<(F::File, Metadata)> {
            self.note("open_file", &[name]);
            self.fs.open_file_with_metadata(parent, name)
        }
        fn read_file(&self, file: &F::File) -> io::Result<Vec<u8>> {
            self.note("read_file", &[]);
            self.fs.read_file(file)
        }
        fn read_link(&self, parent: &F::Dir, name: &Name) -> io::Result<PathBuf> {
            self.note("read_link", &[name]);
            self.fs.read_link(parent, name)
        }
        fn metadata(&self, parent: &F::Dir, name: &Name) -> io::Result<Metadata> {
            self.note("metadata", &[name]);
            self.fs.metadata(parent, name)
        }
        fn read_dir(&self, dir: &F::Dir) -> io::Result<Vec<Name>> {
            self.note("read_dir", &[]);
            self.fs.read_dir(dir)
        }
    }

    impl<F: Fs> Fs for Recorder<'_, F> {
        fn scratch_nonce(&self) -> io::Result<u64> {
            self.note("scratch_nonce", &[]);
            let mut nonces = self.nonces.lock().unwrap();
            let value = match self.replay {
                Some(replay) => *replay.get(nonces.len()).expect("extra nonce requested"),
                None => self.fs.scratch_nonce()?,
            };
            nonces.push(value);
            Ok(value)
        }
        fn create_dir(&self, parent: &F::Dir, name: &Name, mode: Permissions) -> io::Result<()> {
            self.note("create_dir", &[name]);
            self.fs.create_dir(parent, name, mode)
        }
        fn remove_dir(&self, parent: &F::Dir, name: &Name) -> io::Result<()> {
            self.note("remove_dir", &[name]);
            self.fs.remove_dir(parent, name)
        }
        fn create_file(
            &self,
            parent: &F::Dir,
            name: &Name,
            mode: Permissions,
        ) -> io::Result<F::File> {
            self.note("create_file", &[name]);
            self.fs.create_file(parent, name, mode)
        }
        fn write(&self, file: &mut F::File, bytes: &[u8]) -> io::Result<()> {
            self.note("write", &[]);
            self.fs.write(file, bytes)
        }
        fn set_mode(&self, file: &F::File, mode: Permissions) -> io::Result<()> {
            self.note("set_mode", &[]);
            self.fs.set_mode(file, mode)
        }
        fn set_dir_mode(&self, dir: &F::Dir, mode: Permissions) -> io::Result<()> {
            self.note("set_dir_mode", &[]);
            self.fs.set_dir_mode(dir, mode)
        }
        fn sync_file(&self, file: &F::File) -> io::Result<()> {
            self.note("sync_file", &[]);
            self.fs.sync_file(file)
        }
        fn sync_dir(&self, dir: &F::Dir) -> io::Result<()> {
            self.note("sync_dir", &[]);
            self.fs.sync_dir(dir)
        }
        fn rename(&self, a: &F::Dir, from: &Name, b: &F::Dir, to: &Name) -> io::Result<()> {
            self.note("rename", &[from, to]);
            self.fs.rename(a, from, b, to)
        }
        fn rename_noreplace(
            &self,
            a: &F::Dir,
            from: &Name,
            b: &F::Dir,
            to: &Name,
        ) -> io::Result<()> {
            self.note("rename_noreplace", &[from, to]);
            self.fs.rename_noreplace(a, from, b, to)
        }
        fn exchange(&self, a: &F::Dir, first: &Name, b: &F::Dir, second: &Name) -> io::Result<()> {
            self.note("exchange", &[first, second]);
            self.fs.exchange(a, first, b, second)
        }
        fn unlink(&self, parent: &F::Dir, name: &Name) -> io::Result<()> {
            self.note("unlink", &[name]);
            self.fs.unlink(parent, name)
        }
        fn symlink(&self, parent: &F::Dir, name: &Name, target: &Path) -> io::Result<()> {
            self.note("symlink", &[name]);
            self.fs.symlink(parent, name, target)
        }
        fn hard_link(&self, a: &F::Dir, from: &Name, b: &F::Dir, to: &Name) -> io::Result<()> {
            self.note("hard_link", &[from, to]);
            self.fs.hard_link(a, from, b, to)
        }
    }

    const HOME: &str = "/home/u";
    const STATE: &str = "/state";

    fn name(text: &str) -> Name {
        Name::new(text).unwrap()
    }

    /// A deployment of these files: `(destination, mode, bytes)`.
    fn planned(files: &[(&str, Mode, &[u8])]) -> Planned {
        let mut slots = Vec::new();
        let mut publish = Vec::new();
        for (destination, mode, bytes) in files {
            let leaf = name(destination.rsplit('/').next().unwrap());
            let area = if *mode == Mode::Link {
                Area::Shared
            } else {
                Area::Private
            };
            let file = Publish {
                area,
                name: leaf,
                body: Body::File {
                    bytes: bytes.to_vec(),
                    executable: false,
                },
            };
            let (object, source) = match mode {
                Mode::Link | Mode::Whole => {
                    (file.digest(), Some(format!("{STATE}/{}", file.path())))
                }
                Mode::Block => (observe::block_digest(bytes), Some(file.path())),
                Mode::Copy | Mode::Patch | Mode::Seed | Mode::Absent => (file.digest(), None),
            };
            slots.push(Slot {
                destination: (*destination).to_owned(),
                mode: *mode,
                object,
                exec: false,
                private: false,
                displaced: None,
                command: false,
                source,
                external_target: None,
                keys: None,
            });
            publish.push(file);
        }
        slots.sort_by(|a, b| a.destination.cmp(&b.destination));
        Planned {
            generation: Generation {
                format: generation::FORMAT,
                env: None,
                mirrors: Vec::new(),
                tools: Vec::new(),
                vars: Vec::new(),
                over: Vec::new(),
                hooks: Vec::new(),
                bin: None,
                slots,
            },
            publish,
            tool_copies: std::collections::BTreeMap::new(),
            tool_links: Vec::new(),
        }
    }

    /// Write `bytes` at `path` below the root of `fs`, as a user would.
    fn write<F: Fs>(fs: &F, path: &str, bytes: &[u8]) {
        let (parent, leaf) = path.rsplit_once('/').unwrap();
        let mut dir = fs.root().unwrap();
        for part in parent.split('/').filter(|part| !part.is_empty()) {
            match fs.create_dir(&dir, &name(part), Permissions::new(0o755)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("{error}"),
            }
            dir = fs.open_dir(&dir, &name(part)).unwrap();
        }
        let mut file = fs
            .create_file(&dir, &name(leaf), Permissions::new(0o644))
            .unwrap();
        fs.write(&mut file, bytes).unwrap();
        fs.set_mode(&file, Permissions::new(0o644)).unwrap();
        fs.sync_file(&file).unwrap();
    }

    /// The calls of each of three deployments on `fs`: the first installs
    /// a link, a copy and a block into a file of the user's, and takes over
    /// another file of the user's; the second withdraws the link, replaces
    /// the copy and drops the block; the third deploys nothing.
    fn deployments<F: Fs>(fs: &F, replay: Option<&[u64]>) -> (Vec<Vec<Call>>, Vec<u64>) {
        write(fs, &format!("{HOME}/.profile"), b"export A=1\n");
        write(fs, &format!("{HOME}/.taken"), b"theirs\n");
        let state = open_state(fs, Path::new(STATE)).unwrap();
        let host = Host::new([("HOME".into(), HOME.into())], None, []);
        let spawn = MemSpawn::new();
        let recorder = Recorder::new(fs, replay);
        let caps = DeployCaps {
            fs: &recorder,
            spawn: &spawn,
            state: &state,
            host: &host,
            home: Path::new(HOME),
            workspace: Path::new("/ws"),
        };
        let locks = MemLocks::new();
        let plans = [
            planned(&[
                ("~/.config/a", Mode::Link, b"a\n"),
                ("~/.b", Mode::Copy, b"b1\n"),
                ("~/.profile", Mode::Block, b"export B=2\n"),
                ("~/.taken", Mode::Copy, b"ours\n"),
            ]),
            planned(&[("~/.b", Mode::Copy, b"b2\n")]),
            planned(&[]),
        ];
        let consent = Consent {
            all: true,
            paths: Vec::new(),
        };
        let calls = plans
            .into_iter()
            .map(|plan| {
                let held = lifecycle(&locks).unwrap();
                let (settled, _) = recover(&held, &locks, &caps).unwrap();
                recorder.take();
                let applied = deploy::apply(&settled, plan, &consent, &caps).unwrap();
                assert!(matches!(applied, Applied::Converged { .. }), "{applied:?}");
                recorder.take()
            })
            .collect();
        (calls, recorder.nonces.into_inner().unwrap())
    }

    /// The calls that change a temporary below `$HOME` or rename one, in
    /// order: what converge does to the destinations.
    pub fn effects(calls: &[Call]) -> Vec<Call> {
        const CHANGES: [&str; 7] = [
            "rename",
            "rename_noreplace",
            "exchange",
            "unlink",
            "symlink",
            "create_file",
            "hard_link",
        ];
        calls
            .iter()
            .filter(|Call(method, names)| {
                CHANGES.contains(method)
                    && names.iter().any(|name| {
                        name.starts_with(".gripsack.") || name.starts_with("gripsack-kept-")
                    })
            })
            .cloned()
            .collect()
    }

    pub fn mem(nonces: &[u64]) -> Vec<Vec<Call>> {
        let (calls, used) = deployments(&MemFs::new(), Some(nonces));
        assert_eq!(used, nonces);
        calls
    }

    pub fn real(root: &Path) -> (Vec<Vec<Call>>, Vec<u64>) {
        deployments(&super::real_fs(root), None)
    }

    /// Which visible slot participated in this destination's namespace
    /// operation. Its nonce is fresh; its role, order and operands are not.
    pub fn slot<'a>(effects: &'a [Call], dest: &str) -> &'a str {
        effects
            .iter()
            .find_map(|Call(method, names)| match names.as_slice() {
                [a, b] if matches!(*method, "rename_noreplace" | "exchange") => {
                    if a == dest && b.starts_with("gripsack-kept-") {
                        Some(b.as_str())
                    } else if b == dest && a.starts_with("gripsack-kept-") {
                        Some(a.as_str())
                    } else {
                        None
                    }
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no visible slot for {dest} in {effects:?}"))
    }
}

// claim: DEP-8
#[test]
fn commands() {
    use commands::{Call, effects, slot};
    let root = tempfile::tempdir().unwrap();
    let (real, nonces) = {
        let _alone = SPAWNING.lock().unwrap();
        commands::real(root.path())
    };
    let mem = commands::mem(&nonces);
    // The interpreter asks the two filesystems the same questions and makes
    // the same changes, call for call.
    assert_eq!(mem, real);

    let call = |method, names: &[&str]| {
        Call(
            method,
            names.iter().map(|name| (*name).to_owned()).collect(),
        )
    };
    let first = effects(&mem[0]);
    let second = effects(&mem[1]);
    let third = effects(&mem[2]);
    let destinations = ["a", ".b", ".profile", ".taken"];
    let [a, b, profile, taken] = destinations.map(|dest| slot(&first, dest));
    // Each command is the port calls its row of the command table names,
    // destination by destination in the order of the work list.
    assert_eq!(
        first,
        [
            // Install into absence: `Create`, the temporary renamed without
            // replacing.
            call("create_file", &[b]),
            call("rename_noreplace", &[b, ".b"]),
            call("symlink", &[a]),
            call("rename_noreplace", &[a, "a"]),
            // A block into the user's file: `Splice`, then `Discard` of what
            // was read, which is what came out.
            call("create_file", &[profile]),
            call("exchange", &[profile, ".profile"]),
            call("unlink", &[profile]),
            // Taken over: `Exchange`, then `Discard` of what came out,
            // which this generation's manifest names as displaced.
            call("create_file", &[taken]),
            call("exchange", &[taken, ".taken"]),
            call("unlink", &[taken]),
        ]
    );
    let [a, b, profile, taken] = destinations.map(|dest| slot(&second, dest));
    assert_eq!(
        second,
        [
            // Remove: `Withdraw` renames the destination to the temporary,
            // then `Discard`.
            call("rename_noreplace", &["a", a]),
            call("unlink", &[a]),
            // The block leaves the user's file: `Splice`.
            call("create_file", &[profile]),
            call("exchange", &[profile, ".profile"]),
            call("unlink", &[profile]),
            // Restore what was taken over: `Exchange` with Gripsack's own.
            call("create_file", &[taken]),
            call("exchange", &[taken, ".taken"]),
            call("unlink", &[taken]),
            // Install over its own object: `Exchange`, `Discard`.
            call("create_file", &[b]),
            call("exchange", &[b, ".b"]),
            call("unlink", &[b]),
        ]
    );
    let b = slot(&third, ".b");
    assert_eq!(
        third,
        [call("rename_noreplace", &[".b", b]), call("unlink", &[b]),]
    );
    // `ClearPending` is the last effect of every convergence: `pending`
    // goes, and then the state directory is synced.
    for calls in &mem {
        assert_eq!(
            calls[calls.len() - 2..],
            [call("unlink", &["pending"]), call("sync_dir", &[])]
        );
    }
}

/// `DEP-12` on the real filesystem: after every kind of install the
/// destination has exactly the entry's kind and the bits `written` gives,
/// whatever the umask, and observing it gives `met` (the next apply of the
/// same plan writes nothing): `0644` and `0755` into absence, `0600` and
/// `0700` into absence on a rollback to a generation whose copies are
/// private, `0664` kept over a `0664` file that is the same, a link that
/// resolves to `store/DIGEST/NAME` with the destination's final component,
/// and a splice that leaves the user's file with its bits.
mod installed {
    use gripsack_engine::deploy::generation::{self, Generation, Mode, Slot};
    use gripsack_engine::deploy::stage::{Body, Publish};
    use gripsack_engine::deploy::{
        self, Applied, Consent, DeployCaps, Planned, lifecycle, observe, recover,
    };
    use gripsack_engine::env::open_state;
    use gripsack_engine::port::{Host, MemLocks, MemSpawn, Name};
    use gripsack_engine::store::Area;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    const HOME: &str = "/home/u";
    const STATE: &str = "/state";

    /// `(destination, mode, bytes, executable)`.
    type File<'a> = (&'a str, Mode, &'a [u8], bool);

    const PLAN: [File<'static>; 7] = [
        ("~/.plain", Mode::Copy, b"p\n", false),
        ("~/.tool", Mode::Copy, b"t\n", true),
        ("~/.secret", Mode::Copy, b"s\n", false),
        ("~/.secretx", Mode::Copy, b"x\n", true),
        ("~/.group", Mode::Copy, b"g\n", false),
        ("~/.config/app/link.toml", Mode::Link, b"l\n", false),
        ("~/.profile", Mode::Block, b"export B=2\n", false),
    ];

    fn planned(files: &[File<'_>]) -> Planned {
        let mut slots = Vec::new();
        let mut publish = Vec::new();
        for (destination, mode, bytes, executable) in files {
            let leaf = Name::new(destination.rsplit('/').next().unwrap()).unwrap();
            let file = Publish {
                area: if *mode == Mode::Link {
                    Area::Shared
                } else {
                    Area::Private
                },
                name: leaf,
                body: Body::File {
                    bytes: bytes.to_vec(),
                    executable: *executable && *mode != Mode::Block,
                },
            };
            let (object, source) = match mode {
                Mode::Link | Mode::Whole => {
                    (file.digest(), Some(format!("{STATE}/{}", file.path())))
                }
                Mode::Block => (observe::block_digest(bytes), Some(file.path())),
                Mode::Copy | Mode::Patch | Mode::Seed | Mode::Absent => (file.digest(), None),
            };
            slots.push(Slot {
                destination: (*destination).to_owned(),
                mode: *mode,
                object,
                exec: *executable && *mode != Mode::Block,
                private: false,
                displaced: None,
                command: false,
                source,
                external_target: None,
                keys: None,
            });
            publish.push(file);
        }
        slots.sort_by(|a, b| a.destination.cmp(&b.destination));
        Planned {
            generation: Generation {
                format: generation::FORMAT,
                env: None,
                mirrors: Vec::new(),
                tools: Vec::new(),
                vars: Vec::new(),
                over: Vec::new(),
                hooks: Vec::new(),
                bin: None,
                slots,
            },
            publish,
            tool_copies: std::collections::BTreeMap::new(),
            tool_links: Vec::new(),
        }
    }

    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path)
            .unwrap()
            .permissions()
            .mode()
            & 0o7777
    }

    /// What the user had before Gripsack: written as a user would.
    fn theirs(root: &Path, rest: &str, bytes: &[u8], bits: u32) {
        let path = root.join("home/u").join(rest);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(bits)).unwrap();
    }

    /// `path` with every link resolved, as a path of the filesystem whose
    /// root is `root`, which the links are written for.
    fn resolve(root: &Path, path: &Path) -> std::path::PathBuf {
        let mut done = std::path::PathBuf::from("/");
        let mut rest: Vec<std::ffi::OsString> = path
            .components()
            .rev()
            .filter_map(|part| match part {
                std::path::Component::Normal(name) => Some(name.to_owned()),
                _ => None,
            })
            .collect();
        let mut hops = 0;
        while let Some(part) = rest.pop() {
            let next = done.join(&part);
            let real = root.join(next.strip_prefix("/").unwrap());
            match std::fs::read_link(&real) {
                Ok(target) => {
                    hops += 1;
                    assert!(hops < 40, "a loop at {}", next.display());
                    if target.is_absolute() {
                        done = std::path::PathBuf::from("/");
                    }
                    for part in target.components().rev() {
                        match part {
                            std::path::Component::Normal(name) => rest.push(name.to_owned()),
                            std::path::Component::ParentDir => rest.push("..".into()),
                            _ => {}
                        }
                    }
                }
                Err(_) if part == ".." => {
                    done.pop();
                }
                Err(_) => done = next,
            }
        }
        done
    }

    /// The deployments on the filesystem below `root`.
    pub fn run(root: &Path) {
        let fs = super::real_fs(root);
        theirs(root, ".secret", b"s\n", 0o600);
        theirs(root, ".secretx", b"x\n", 0o700);
        theirs(root, ".group", b"g\n", 0o664);
        theirs(root, ".profile", b"export A=1\n", 0o640);
        let state = open_state(&fs, Path::new(STATE)).unwrap();
        let host = Host::new([("HOME".into(), HOME.into())], None, []);
        let spawn = MemSpawn::new();
        let caps = DeployCaps {
            fs: &fs,
            spawn: &spawn,
            state: &state,
            host: &host,
            home: Path::new(HOME),
            workspace: Path::new("/ws"),
        };
        let locks = MemLocks::new();
        let apply = |files: &[File<'_>]| {
            let held = lifecycle(&locks).unwrap();
            let (settled, _) = recover(&held, &locks, &caps).unwrap();
            deploy::apply(&settled, planned(files), &Consent::default(), &caps).unwrap()
        };
        let home = |rest: &str| root.join("home/u").join(rest);
        let bits = |wanted: &[(&str, u32)]| {
            for (rest, bits) in wanted {
                assert_eq!(mode(&home(rest)), *bits, "~/{rest}");
            }
        };

        let applied = apply(&PLAN);
        assert!(matches!(applied, Applied::Converged { .. }), "{applied:?}");
        bits(&[
            (".plain", 0o644),
            (".tool", 0o755),
            (".secret", 0o600),
            (".secretx", 0o700),
            (".group", 0o664),
            (".profile", 0o640),
        ]);
        assert_eq!(
            std::fs::read_to_string(home(".profile"))
                .unwrap()
                .lines()
                .next(),
            Some("export A=1")
        );
        // The link resolves into the store, to a file with its own name.
        let resolved = resolve(root, Path::new("/home/u/.config/app/link.toml"));
        assert_eq!(resolved.file_name().unwrap(), "link.toml");
        assert_eq!(
            resolved.parent().unwrap().parent().unwrap(),
            Path::new("/state/store")
        );
        let stored = root.join(resolved.strip_prefix("/").unwrap());
        assert_eq!(std::fs::read(&stored).unwrap(), b"l\n");
        assert_eq!(mode(&stored), 0o444);
        // Observed, every destination is met: nothing to do.
        let again = apply(&PLAN);
        assert!(matches!(again, Applied::Unchanged(_)), "{again:?}");

        // Unmanaged, the private copies give way to the user's own files,
        // which had the same bytes (`DEP-59`). With those gone, a rollback to
        // the generation whose copies are private writes them into absence
        // `0600` and `0700`, whatever the umask.
        let fewer: Vec<File<'_>> = PLAN
            .iter()
            .copied()
            .filter(|(destination, ..)| !destination.starts_with("~/.secret"))
            .collect();
        assert!(matches!(apply(&fewer), Applied::Converged { .. }));
        bits(&[(".secret", 0o600), (".secretx", 0o700)]);
        assert_eq!(std::fs::read(home(".secret")).unwrap(), b"s\n");
        std::fs::remove_file(home(".secret")).unwrap();
        std::fs::remove_file(home(".secretx")).unwrap();
        let held = lifecycle(&locks).unwrap();
        let (settled, _) = recover(&held, &locks, &caps).unwrap();
        let converging = deploy::rollback(&settled, Some(1), &caps).unwrap();
        deploy::converge(converging, &caps).unwrap();
        drop(held);
        bits(&[(".secret", 0o600), (".secretx", 0o700), (".plain", 0o644)]);
        let again = apply(&PLAN);
        assert!(matches!(again, Applied::Unchanged(_)), "{again:?}");
    }
}

/// The filesystem of `path`, as `statfs` names it.
fn filesystem(path: &std::path::Path) -> u64 {
    rustix::fs::statfs(path).map_or(0, |stat| stat.f_type as u64)
}

// claim: DEP-12
#[test]
fn installed_is_met() {
    const TMPFS_MAGIC: u64 = 0x0102_1994;
    // Cargo's own directory for test files is in the target directory, on
    // the disk of the build (ext4 in the `test` image); the temporary
    // directory may be another; `/dev/shm` is a tmpfs.
    let mut bases = vec![
        std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")),
        std::env::temp_dir(),
    ];
    let shm = std::path::Path::new("/dev/shm");
    if filesystem(shm) == TMPFS_MAGIC {
        bases.push(shm.to_path_buf());
    } else {
        eprintln!("no tmpfs at /dev/shm here");
    }
    for base in bases {
        std::fs::create_dir_all(&base).unwrap();
        eprintln!("{} is filesystem {:#x}", base.display(), filesystem(&base));
        under_each_umask_in(&base, |_, state| {
            installed::run(state.parent().unwrap());
        });
    }
}
