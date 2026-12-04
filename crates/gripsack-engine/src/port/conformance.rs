//! Spec: docs/spec/architecture.md
//!
//! One behavioural suite per port, run against the in-memory fake here and
//! against the real adapter in `gripsack-host/tests/conformance.rs`. For the
//! filesystem: the volatile semantics of every operation (S1, errors,
//! no-follow) must agree, or `MemFs` explorations would prove things about a
//! different filesystem.
use super::*;
use std::io::ErrorKind;

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

fn write_file<S: Fs>(fs: &S, dir: &S::Dir, at: &str, bytes: &[u8]) {
    let mut file = fs
        .create_file(dir, &name(at), Permissions::new(0o600))
        .unwrap();
    fs.write(&mut file, bytes).unwrap();
    fs.sync_file(&file).unwrap();
}

/// The filesystem suite, for any [`Fs`] opened on an empty root.
pub fn fs<S: Fs>(fs: &S) {
    let root = fs.root().unwrap();
    // exclusive creation (S1)
    fs.create_dir(&root, &name("d"), Permissions::new(0o755))
        .unwrap();
    let error = fs
        .create_dir(&root, &name("d"), Permissions::new(0o755))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::AlreadyExists);
    let d = fs.open_dir(&root, &name("d")).unwrap();
    write_file(fs, &d, "a", b"alpha");
    let error = fs
        .create_file(&d, &name("a"), Permissions::new(0o600))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::AlreadyExists);

    // writes append; reads see the whole file; modes are exact after fchmod
    let mut file = fs
        .create_file(&d, &name("b"), Permissions::new(0o600))
        .unwrap();
    fs.write(&mut file, b"be").unwrap();
    fs.write(&mut file, b"ta").unwrap();
    fs.set_mode(&file, Permissions::new(0o640)).unwrap();
    assert_eq!(fs.read_file(&file).unwrap(), b"beta");
    let meta = fs.metadata(&d, &name("b")).unwrap();
    assert_eq!(meta.kind, ObjectKind::File);
    assert_eq!(meta.len, 4);
    assert_eq!(meta.permissions, Permissions::new(0o640));

    // replacing rename keeps the source inode under the target name (S1)
    let b_object = meta.object;
    let (old_file, old_meta) = fs.open_file_with_metadata(&d, &name("a")).unwrap();
    assert_eq!(old_meta, fs.metadata(&d, &name("a")).unwrap());
    fs.rename(&d, &name("b"), &d, &name("a")).unwrap();
    assert_eq!(fs.read(&d, &name("a")).unwrap(), b"beta");
    assert_eq!(fs.metadata(&d, &name("a")).unwrap().object, b_object);
    assert_ne!(old_meta.object, b_object);
    assert_eq!(fs.read_file(&old_file).unwrap(), b"alpha");
    assert_eq!(
        fs.metadata(&d, &name("b")).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(fs.read_dir(&d).unwrap(), vec![name("a")]);

    // RENAME_NOREPLACE refuses an existing target, across directories too
    write_file(fs, &root, "c", b"gamma");
    let error = fs
        .rename_noreplace(&root, &name("c"), &d, &name("a"))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::AlreadyExists);
    fs.rename_noreplace(&root, &name("c"), &d, &name("c"))
        .unwrap();
    assert_eq!(fs.read(&d, &name("c")).unwrap(), b"gamma");

    // RENAME_EXCHANGE swaps two existing names and each object keeps its
    // inode: within a directory, across directories and between kinds
    let a_object = fs.metadata(&d, &name("a")).unwrap().object;
    let c_object = fs.metadata(&d, &name("c")).unwrap().object;
    fs.exchange(&d, &name("a"), &d, &name("c")).unwrap();
    assert_eq!(fs.read(&d, &name("a")).unwrap(), b"gamma");
    assert_eq!(fs.read(&d, &name("c")).unwrap(), b"beta");
    assert_eq!(fs.metadata(&d, &name("a")).unwrap().object, c_object);
    assert_eq!(fs.metadata(&d, &name("c")).unwrap().object, a_object);
    write_file(fs, &root, "top", b"top");
    fs.exchange(&root, &name("top"), &d, &name("a")).unwrap();
    assert_eq!(fs.read(&root, &name("top")).unwrap(), b"gamma");
    assert_eq!(fs.read(&d, &name("a")).unwrap(), b"top");
    // a missing destination or source is NotFound, and nothing moves
    for (first, second) in [("top", "missing"), ("missing", "a")] {
        let error = fs
            .exchange(&root, &name(first), &d, &name(second))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::NotFound, "{first} <-> {second}");
    }
    assert_eq!(fs.read(&root, &name("top")).unwrap(), b"gamma");
    assert_eq!(fs.read(&d, &name("a")).unwrap(), b"top");
    assert_eq!(fs.read_dir(&d).unwrap(), vec![name("a"), name("c")]);
    // a file and a directory may swap; a directory and its own child may not
    fs.create_dir(&root, &name("x"), Permissions::new(0o755))
        .unwrap();
    fs.exchange(&root, &name("top"), &root, &name("x")).unwrap();
    assert_eq!(
        fs.metadata(&root, &name("top")).unwrap().kind,
        ObjectKind::Dir
    );
    assert_eq!(fs.read(&root, &name("x")).unwrap(), b"gamma");
    assert!(fs.exchange(&root, &name("d"), &d, &name("a")).is_err());
    fs.remove_dir(&root, &name("top")).unwrap();
    fs.unlink(&root, &name("x")).unwrap();

    // symlinks are stored verbatim and never followed
    fs.symlink(&root, &name("link"), Path::new("d")).unwrap();
    assert_eq!(
        fs.read_link(&root, &name("link")).unwrap(),
        PathBuf::from("d")
    );
    assert_eq!(
        fs.metadata(&root, &name("link")).unwrap().kind,
        ObjectKind::Symlink
    );
    assert!(fs.open_dir(&root, &name("link")).is_err());
    fs.symlink(&root, &name("flink"), Path::new("d/a")).unwrap();
    assert!(fs.open_file(&root, &name("flink")).is_err());
    assert_eq!(
        fs.create_file(&root, &name("flink"), Permissions::new(0o600))
            .unwrap_err()
            .kind(),
        ErrorKind::AlreadyExists
    );
    assert!(fs.read_link(&d, &name("a")).is_err());

    // kind errors
    assert!(fs.open_file(&root, &name("d")).is_err());
    assert!(fs.open_dir(&d, &name("a")).is_err());
    assert!(fs.unlink(&root, &name("d")).is_err());
    assert_eq!(
        fs.remove_dir(&root, &name("d")).unwrap_err().kind(),
        ErrorKind::DirectoryNotEmpty
    );
    fs.create_dir(&root, &name("e"), Permissions::new(0o755))
        .unwrap();
    let e = fs.open_dir(&root, &name("e")).unwrap();
    write_file(fs, &e, "x", b"x");
    assert_eq!(
        fs.rename(&root, &name("d"), &root, &name("e"))
            .unwrap_err()
            .kind(),
        ErrorKind::DirectoryNotEmpty
    );
    assert!(fs.rename(&root, &name("d"), &d, &name("inside")).is_err());

    // remove_tree is unlinks and rmdirs, children first
    fs.remove_tree(&root, &name("d")).unwrap();
    fs.remove_tree(&root, &name("e")).unwrap();
    fs.unlink(&root, &name("link")).unwrap();
    fs.unlink(&root, &name("flink")).unwrap();
    assert!(fs.read_dir(&root).unwrap().is_empty());
    fs.sync_dir(&root).unwrap();
}

/// The scratch-space suite, for any [`Spool`].
pub fn spool<P: Spool>(spool: &P) {
    use std::io::{Read, Seek, SeekFrom, Write};
    let mut file = spool.create().unwrap();
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).unwrap();
    assert!(bytes.is_empty(), "a new spool file is empty");

    // what was written is read back from the start, whole
    file.write_all(b"hello ").unwrap();
    file.write_all(b"world").unwrap();
    assert_eq!(file.seek(SeekFrom::Start(0)).unwrap(), 0);
    file.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"hello world");

    // seeking addresses bytes: overwrite in place, measure from the end
    file.seek(SeekFrom::Start(6)).unwrap();
    file.write_all(b"W").unwrap();
    assert_eq!(file.seek(SeekFrom::End(0)).unwrap(), 11);
    file.seek(SeekFrom::Start(6)).unwrap();
    let mut tail = [0; 5];
    file.read_exact(&mut tail).unwrap();
    assert_eq!(&tail, b"World");

    // files are independent of each other
    let mut other = spool.create().unwrap();
    other.write_all(b"x").unwrap();
    other.seek(SeekFrom::Start(0)).unwrap();
    bytes.clear();
    other.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"x");
    assert_eq!(file.seek(SeekFrom::End(0)).unwrap(), 11);
}

/// The clock suite, for any [`Clock`]: readings never go back.
pub fn clock<C: Clock>(clock: &C) {
    let mut last = clock.now();
    for _ in 0..1000 {
        let now = clock.now();
        assert!(now >= last, "{now:?} after {last:?}");
        last = now;
    }
}

/// The suite for a [`Host`] snapshot, whoever took it: it holds only the
/// variables the port names, and absolute library directories.
pub fn host(host: &Host) {
    super::host::check(host).unwrap();
}

#[test]
fn a_written_host_meets_the_suite() {
    host(&Host::default());
    host(&Host::new(
        [
            ("HOME".into(), "/home/u".into()),
            ("USER".into(), "u".into()),
        ],
        Some((2, 39)),
        ["/lib64".into()],
    ));
}

/// The lock suite, for any [`Locks`] nobody else is using. It asks only
/// what never waits: a request that would have to wait is the adapter's own
/// test, because the fake reports it and the real one sleeps.
pub fn locks<L: Locks>(locks: &L) {
    let (store, lifecycle) = (name("store"), name("lifecycle"));
    assert!(!locks.held(&store).unwrap(), "never locked, so not held");

    // shared holders coexist, and the lock is held until the last lets go
    let first = locks.shared(&store).unwrap();
    assert!(locks.held(&store).unwrap());
    let second = locks.shared(&store).unwrap();
    drop(first);
    assert!(locks.held(&store).unwrap());
    drop(second);
    assert!(!locks.held(&store).unwrap());

    // an exclusive holder is seen, names are independent, and a released
    // lock can be taken again
    let writer = locks.exclusive(&store).unwrap();
    assert!(locks.held(&store).unwrap());
    assert!(!locks.held(&lifecycle).unwrap());
    let other = locks.exclusive(&lifecycle).unwrap();
    drop(writer);
    assert!(!locks.held(&store).unwrap());
    assert!(locks.held(&lifecycle).unwrap());
    drop(locks.exclusive(&store).unwrap());
    drop(other);
    assert!(!locks.held(&lifecycle).unwrap());
}

#[test]
fn mem_locks_meet_the_suite() {
    locks(&MemLocks::new());
}

#[test]
fn mem_clock_meets_the_suite() {
    clock(&MemClock::new());
    clock(&MemClock::ticking(std::time::Duration::from_millis(1)));
}

#[test]
fn mem_spool_meets_the_suite() {
    spool(&MemSpool::new());
}

#[test]
fn mem_fs_meets_the_suite() {
    fs(&MemFs::new());
}

#[test]
fn names_are_single_components() {
    for bad in ["", ".", "..", "a/b", "/", "a\0b"] {
        assert!(Name::new(bad).is_err(), "{bad:?}");
    }
    for good in ["a", ".hidden", "...", "run.json", "a b"] {
        assert!(Name::new(good).is_ok(), "{good:?}");
    }
}
