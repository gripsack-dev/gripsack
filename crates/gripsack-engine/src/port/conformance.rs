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

    // chunked reads hand over exactly the bytes `read_file` returns, in
    // order, past any chunk size and for an empty file (#676)
    let long: Vec<u8> = (0..300_007u32).map(|i| (i % 251) as u8).collect();
    fs.create_dir(&root, &name("r"), Permissions::new(0o755))
        .unwrap();
    let r = fs.open_dir(&root, &name("r")).unwrap();
    write_file(fs, &r, "long", &long);
    write_file(fs, &r, "empty", b"");
    write_file(fs, &r, "short", b"beta");
    for (file, wanted) in [
        ("long", long.as_slice()),
        ("empty", b"".as_slice()),
        ("short", b"beta"),
    ] {
        let file = fs.open_file(&r, &name(file)).unwrap();
        let mut read = Vec::new();
        fs.read_chunks(&file, &mut |chunk| read.extend_from_slice(chunk))
            .unwrap();
        assert_eq!(read, wanted);
        assert_eq!(fs.read_file(&file).unwrap(), wanted);
    }
    fs.remove_tree(&root, &name("r")).unwrap();

    // several files' barriers at once, none, one and more than one worker's
    // share, leave every file as it was written (#770)
    fs.create_dir(&root, &name("s"), Permissions::new(0o755))
        .unwrap();
    let s = fs.open_dir(&root, &name("s")).unwrap();
    for count in [0usize, 1, 37] {
        let files: Vec<_> = (0..count)
            .map(|i| {
                let leaf = format!("f{count}-{i}");
                write_file(fs, &s, &leaf, leaf.as_bytes());
                fs.open_file(&s, &name(&leaf)).unwrap()
            })
            .collect();
        fs.sync_files(&files).unwrap();
        for (i, file) in files.iter().enumerate() {
            assert_eq!(
                fs.read_file(file).unwrap(),
                format!("f{count}-{i}").as_bytes()
            );
        }
    }
    fs.remove_tree(&root, &name("s")).unwrap();
    let meta = fs.metadata(&d, &name("b")).unwrap();
    assert_eq!(meta.kind, ObjectKind::File);
    assert_eq!(meta.len, 4);
    assert_eq!(meta.permissions, Permissions::new(0o640));

    // a directory's mode is exact after fchmod on its handle
    fs.create_dir(&root, &name("m"), Permissions::new(0o700))
        .unwrap();
    let m = fs.open_dir(&root, &name("m")).unwrap();
    fs.set_dir_mode(&m, Permissions::new(0o750)).unwrap();
    fs.sync_dir(&m).unwrap();
    let made = fs.metadata(&root, &name("m")).unwrap();
    assert_eq!(made.kind, ObjectKind::Dir);
    assert_eq!(made.permissions, Permissions::new(0o750));
    fs.remove_dir(&root, &name("m")).unwrap();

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

    // a lock that was passed on is not released when its guard is gone: it
    // is this process's until it exits (the heirs are the adapter's own test)
    let root = locks.exclusive(&name("root")).unwrap();
    locks.pass_on(root).unwrap();
    assert!(locks.held(&name("root")).unwrap());
}

/// The programs the spawn suite launches, as `/bin/sh -c SCRIPT`. A fake
/// installs `/bin/sh` with the behaviour of exactly these scripts.
pub mod scripts {
    pub const EXIT_3: &str = "exit 3";
    pub const BOTH_STREAMS: &str = "printf out; printf err >&2";
    pub const ECHO_INPUT: &str = "cat";
    pub const PRINT_A_AND_HOME: &str = "printf '%s|%s' \"$A\" \"$HOME\"";
    pub const PRINT_DIRECTORY: &str = "pwd -P";
}

/// The spawn suite, for any [`Spawn`] that has `/bin/sh`. `dir` is an
/// existing absolute directory without a symlink in its path.
pub fn spawn<S: Spawn>(spawn: &S, dir: &Path) {
    let sh = |script: &str| Launch {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        env: Vec::new(),
        unset: Vec::new(),
        dir: dir.to_owned(),
        input: Vec::new(),
    };

    // the exit code is the program's, and a failure is a status, not an error
    let status = spawn.run(&sh(scripts::EXIT_3)).unwrap();
    assert_eq!(status.code, Some(3));
    assert!(!status.success());

    // the two streams are captured apart
    let status = spawn.run(&sh(scripts::BOTH_STREAMS)).unwrap();
    assert!(status.success());
    assert_eq!(status.stdout, b"out");
    assert_eq!(status.stderr, b"err");

    // input reaches the program and is then closed
    let mut launch = sh(scripts::ECHO_INPUT);
    launch.input = b"fed".to_vec();
    assert_eq!(spawn.run(&launch).unwrap().stdout, b"fed");

    // the environment is the launch's and nothing else
    let mut launch = sh(scripts::PRINT_A_AND_HOME);
    launch.env = vec![("A".into(), "1".into())];
    assert_eq!(spawn.run(&launch).unwrap().stdout, b"1|");

    // the program starts in the launch's directory
    let status = spawn.run(&sh(scripts::PRINT_DIRECTORY)).unwrap();
    let printed = String::from_utf8(status.stdout).unwrap();
    assert_eq!(Path::new(printed.trim_end()), dir);

    // a program that does not exist, and a relative directory, are errors
    // of the launch, for `run` and for `exec` alike
    let mut absent = sh("");
    absent.program = "/nonexistent/gripsack-conformance".into();
    assert_eq!(spawn.run(&absent).unwrap_err().kind(), ErrorKind::NotFound);
    assert_eq!(spawn.exec(&absent).unwrap_err().kind(), ErrorKind::NotFound);
    let mut relative = sh(scripts::EXIT_3);
    relative.dir = "relative".into();
    assert_eq!(
        spawn.run(&relative).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        spawn.exec(&relative).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
}

#[test]
fn mem_spawn_meets_the_suite() {
    let sh = |launch: &Launch| {
        let var = |name: &str| {
            launch
                .env
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_encoded_bytes().to_vec())
                .unwrap_or_default()
        };
        let script = launch.args.get(1).and_then(|script| script.to_str());
        let (code, stdout, stderr) = match script.unwrap() {
            scripts::EXIT_3 => (3, Vec::new(), Vec::new()),
            scripts::BOTH_STREAMS => (0, b"out".to_vec(), b"err".to_vec()),
            scripts::ECHO_INPUT => (0, launch.input.clone(), Vec::new()),
            scripts::PRINT_A_AND_HOME => (0, [var("A"), var("HOME")].join(&b'|'), Vec::new()),
            scripts::PRINT_DIRECTORY => (
                0,
                format!("{}\n", launch.dir.display()).into_bytes(),
                Vec::new(),
            ),
            other => panic!("not a script of the suite: {other}"),
        };
        Status {
            code: Some(code),
            stdout,
            stderr,
        }
    };
    spawn(&MemSpawn::new().program("/bin/sh", sh), Path::new("/work"));
}

/// The body every [`Served::present`] URL answers with.
pub const NET_BODY: &[u8] = b"gripsack conformance body\n";

/// Two URLs a harness serves for [`net_transfers`].
#[derive(Debug, Clone, Copy)]
pub struct Served<'a> {
    /// Answers 200 with [`NET_BODY`].
    pub present: &'a str,
    /// Answers 404.
    pub absent: &'a str,
}

/// What every [`Net`] refuses before it asks anyone: a URL that is not
/// `https`, and a request with no time left.
pub fn net_refusals<N: Net>(net: &N) {
    use std::time::Duration;
    let limits = NetLimits {
        bytes: 1024,
        time: Duration::from_secs(5),
    };
    for url in [
        "http://gripsack.invalid/a",
        "file:///etc/hostname",
        "gripsack.invalid/a",
    ] {
        assert!(
            matches!(net.get(url, None, &[], limits), Err(NetError::NotHttps)),
            "{url}"
        );
    }
    let spent = NetLimits {
        time: Duration::ZERO,
        ..limits
    };
    assert!(matches!(
        net.get("https://gripsack.invalid/a", None, &[], spent),
        Err(NetError::TimedOut)
    ));
    // Every token has the variable it came from, and that is a name.
    let credentials = net.credentials();
    assert_eq!(credentials.variables.len(), net.tokens().len());
    for variable in &credentials.variables {
        assert!(
            variable
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte == b'_'),
            "{variable}"
        );
    }
}

/// The transfer suite, for a [`Net`] and the URLs its harness serves.
pub fn net_transfers<N: Net>(net: &N, served: Served<'_>) {
    use std::io::{Read, Seek, SeekFrom};
    use std::time::Duration;
    let limits = |bytes: usize| NetLimits {
        bytes: bytes as u64,
        time: Duration::from_secs(30),
    };

    // the body is whole, starts at its beginning and can be read again
    let mut body = net.get(served.present, None, &[], limits(1 << 20)).unwrap();
    let mut bytes = Vec::new();
    body.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, NET_BODY);
    body.seek(SeekFrom::Start(9)).unwrap();
    bytes.clear();
    body.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, &NET_BODY[9..]);

    // the byte limit admits a body of exactly that size and refuses, rather
    // than cuts, a longer one
    net.get(served.present, None, &[], limits(NET_BODY.len()))
        .unwrap();
    let short = NET_BODY.len() - 1;
    assert!(matches!(
        net.get(served.present, None, &[], limits(short)),
        Err(NetError::TooLarge { limit }) if limit == short as u64
    ));

    // an error status is that status
    assert!(matches!(
        net.get(served.absent, None, &[], limits(1 << 20)),
        Err(NetError::Status { code: 404, .. })
    ));
}

#[test]
fn mem_net_meets_the_suite() {
    let present = "https://gripsack.test/present";
    let net = MemNet::new().serve(present, NET_BODY);
    net_refusals(&net);
    net_transfers(
        &net,
        Served {
            present,
            absent: "https://gripsack.test/absent",
        },
    );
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
