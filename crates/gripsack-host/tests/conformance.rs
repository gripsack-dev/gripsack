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

#[test]
fn real_fs_meets_the_suite() {
    let home = tempfile::tempdir().unwrap();
    conformance::fs(&RealFs::new(home.path()));
}

#[test]
fn monotonic_clock_meets_the_suite() {
    conformance::clock(&MonotonicClock::start());
}

#[test]
fn host_facts_meet_the_suite() {
    let _alone = SPAWNING.lock().unwrap();
    conformance::host(&gripsack_host::host::host_facts());
}

/// A child between `fork` and `exec` holds a copy of every descriptor of
/// this process, a lock's included, so the lock suite does not run while
/// another test of this binary spawns.
static SPAWNING: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn flock_locks_meet_the_suite() {
    let _alone = SPAWNING.lock().unwrap();
    let home = tempfile::tempdir().unwrap();
    conformance::locks(&FlockLocks::new(home.path().join("locks")));
}

#[test]
fn real_spawn_meets_the_suite() {
    let _alone = SPAWNING.lock().unwrap();
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().canonicalize().unwrap();
    conformance::spawn(&gripsack_host::proc::RealSpawn::default(), &dir);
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
    conformance::fs(&RealFs::new(home.path()));
}

/// The umask belongs to the process: the two tests that change it take
/// turns, and no child is spawned meanwhile.
static UMASK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Run `body` once under each umask, on a fresh directory that holds the
/// state directory `state`.
fn under_each_umask(body: impl Fn(&RealFs, &std::path::Path)) {
    use rustix::fs::Mode;
    let _turn = UMASK.lock().unwrap();
    let _alone = SPAWNING.lock().unwrap();
    for mask in [0o000, 0o022, 0o077] {
        let parent = tempfile::tempdir().unwrap();
        let before = rustix::process::umask(Mode::from_raw_mode(mask));
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            body(&RealFs::new(parent.path()), &parent.path().join("state"));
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
            drop(FlockLocks::new(&dir).exclusive(&name("held")).unwrap());
            assert_eq!(mode(&dir.join("held")), 0o600);
            assert_eq!(mode(&dir), 0o700);
            std::fs::remove_file(dir.join("held")).unwrap();
        }
        std::fs::remove_dir(state.join("locks")).unwrap();
        drop(
            FlockLocks::new(state.join("locks"))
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
