//! Spec: docs/spec/store.md
//!
//! Conda archives into the store, with a fake helper that writes what it is
//! told to into the `MemFs`: what is extracted, what is refused, and what a
//! refusal leaves behind.

mod support;

use gripsack_engine::fetch::conda::helper::{Helper, HelperError};
use gripsack_engine::fetch::conda::package::{Package, PackageCaps, PackageError, fetch_packages};
use gripsack_engine::fetch::conda::protocol::{
    self, DownloadedFile, DownloadedResponse, ErrorResponse, Request, Response,
};
use gripsack_engine::fetch::conda::records::LockedPackage;
use gripsack_engine::fetch::conda::scripts::package_scripts;
use gripsack_engine::fetch::download::Fetch;
use gripsack_engine::fetch::limits::FetchLimits;
use gripsack_engine::port::{
    Fs, FsRead, MemDir, MemFs, MemSpawn, MemSpool, NetSettings, Permissions, Status,
};
use gripsack_engine::store::{Home, Sha256, StoreError, object};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use support::{Item, home, mode, name, objects, staged, tarball};

const HELPER: &str = "/opt/gripsack/gripsack-conda";
const CHANNEL: &str = "https://conda.anaconda.org/conda-forge";

/// A `.conda` archive: a zip of `metadata.json` and two zstd tars.
fn modern(stem: &str, files: &[Item], info: &[Item]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("metadata.json", stored).unwrap();
    zip.write_all(br#"{"conda_pkg_format_version": 2}"#)
        .unwrap();
    for (prefix, items) in [("pkg", files), ("info", info)] {
        zip.start_file(format!("{prefix}-{stem}.tar.zst"), stored)
            .unwrap();
        let packed = zstd::stream::encode_all(tarball(items).as_slice(), 3).unwrap();
        zip.write_all(&packed).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// A `.tar.bz2` archive: one tar with the files and `info/`.
fn legacy(items: &[Item]) -> Vec<u8> {
    let mut encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    encoder.write_all(&tarball(items)).unwrap();
    encoder.finish().unwrap()
}

fn gdb() -> Vec<u8> {
    modern(
        "gdb-15.1-h0_0",
        &[
            Item::File("bin/gdb", b"\x7fELF gdb", 0o755),
            Item::Link("bin/gdb-15", "gdb"),
            Item::File("etc/conda/activate.d/gdb.sh", b"export GDB=1\n", 0o644),
        ],
        &[Item::File("info/index.json", b"{\"name\":\"gdb\"}", 0o644)],
    )
}

fn zlib() -> Vec<u8> {
    legacy(&[
        Item::File("lib/libz.so.1.3", b"\x7fELF z", 0o755),
        Item::Link("lib/libz.so", "libz.so.1.3"),
        Item::File("info/index.json", b"{\"name\":\"zlib\"}", 0o644),
    ])
}

fn locked(file_name: &str, archive: &[u8]) -> LockedPackage {
    LockedPackage {
        name: file_name.split('-').next().unwrap().to_owned(),
        version: "1".into(),
        build: "h0_0".into(),
        url: format!("{CHANNEL}/linux-64/{file_name}"),
        sha256: Sha256::of(archive),
    }
}

fn route(package: &LockedPackage) -> Fetch {
    Fetch::direct(package.url.clone(), package.sha256)
}

/// `/state/staging/N` as the directory the fake helper writes into.
fn download_dir(fs: &MemFs, path: &str) -> MemDir {
    let mut dir = fs.root().unwrap();
    for part in path.split('/').filter(|part| !part.is_empty()) {
        dir = fs.open_dir(&dir, &name(part)).unwrap();
    }
    dir
}

/// A helper that serves `bodies` by URL: each archive it is asked for
/// becomes the file named by the digest the request gave, whatever the
/// bytes hash to. A URL it does not serve is not written.
fn serving(fs: &Arc<MemFs>, bodies: &[(String, Vec<u8>)]) -> MemSpawn {
    let fs = Arc::clone(fs);
    let bodies: BTreeMap<String, Vec<u8>> = bodies.iter().cloned().collect();
    MemSpawn::new().program(HELPER, move |launch| {
        let Request::Download(request) = protocol::decode_request(&launch.input).unwrap() else {
            panic!("not a download");
        };
        let dir = download_dir(&fs, &request.directory);
        assert!(fs.read_dir(&dir).unwrap().is_empty());
        let mut files = Vec::new();
        for archive in &request.archives {
            let Some(body) = bodies.get(&archive.url) else {
                continue;
            };
            let mut file = fs
                .create_file(&dir, &name(&archive.sha256), Permissions::new(0o600))
                .unwrap();
            fs.write(&mut file, body).unwrap();
            files.push(DownloadedFile {
                sha256: archive.sha256.clone(),
                size: body.len() as u64,
            });
        }
        let response = Response::Downloaded(DownloadedResponse {
            attempt: request.attempt,
            files,
        });
        Status {
            stdout: protocol::encode_response(&response).unwrap(),
            ..Status::exited(0)
        }
    })
}

fn fetch_with(
    fs: &MemFs,
    spawn: &MemSpawn,
    home: &Home<MemDir>,
    packages: &[LockedPackage],
) -> Result<Vec<Package>, PackageError> {
    let helper = Helper::new(spawn, Path::new(HELPER), &NetSettings::default());
    let caps = PackageCaps {
        fs,
        spool: &MemSpool::new(),
        helper: &helper,
        home,
        staging: Path::new("/state/staging"),
        limits: FetchLimits::default(),
    };
    fetch_packages(packages, 1, route, &caps, Default::default())
}

fn read(fs: &MemFs, path: &str) -> Vec<u8> {
    let (dir, file) = path.rsplit_once('/').unwrap();
    fs.read(
        &download_dir(fs, &format!("state/store/{dir}")),
        &name(file),
    )
    .unwrap()
}

#[test]
fn each_archive_becomes_one_package_object_named_by_the_archive() {
    let fs = Arc::new(MemFs::new());
    let home = home(&fs).unwrap();
    let (gdb, zlib) = (gdb(), zlib());
    let packages = [
        locked("gdb-15.1-h0_0.conda", &gdb),
        locked("zlib-1.3-h0_0.tar.bz2", &zlib),
    ];
    let spawn = serving(
        &fs,
        &[
            (packages[0].url.clone(), gdb.clone()),
            (packages[1].url.clone(), zlib.clone()),
        ],
    );
    let made = fetch_with(&fs, &spawn, &home, &packages).unwrap();
    assert_eq!(made.len(), 2);
    assert_eq!(made[0].archive, Sha256::of(&gdb));
    assert_eq!(made[1].archive, Sha256::of(&zlib));
    let mut names = [made[0].archive.to_string(), made[1].archive.to_string()];
    names.sort();
    assert_eq!(objects(&fs), names);
    assert!(staged(&fs).is_empty());

    // Both tars of a `.conda` land in one directory; a `.tar.bz2` is a tar.
    let gdb_object = made[0].archive;
    assert_eq!(read(&fs, &format!("{gdb_object}/bin/gdb")), b"\x7fELF gdb");
    assert_eq!(
        read(&fs, &format!("{gdb_object}/info/index.json")),
        b"{\"name\":\"gdb\"}"
    );
    assert_eq!(
        read(&fs, &format!("{}/lib/libz.so.1.3", made[1].archive)),
        b"\x7fELF z"
    );
    // Sealed like any object, and the tree digest is the one to record.
    for package in &made {
        assert_eq!(mode(&fs, &package.archive.to_string()), 0o555);
        assert!(object::verify_package(&package.archive, &package.tree, &home, &*fs).unwrap());
        assert_ne!(package.archive, package.tree);
    }
    assert_eq!(mode(&fs, &format!("{gdb_object}/bin/gdb")), 0o555);
    assert_eq!(mode(&fs, &format!("{gdb_object}/info/index.json")), 0o444);

    // W0308 (#525): the scripts of an extracted package, by name.
    let root = download_dir(&fs, &format!("state/store/{gdb_object}"));
    assert_eq!(
        package_scripts(&*fs, &root).unwrap(),
        ["etc/conda/activate.d/gdb.sh"]
    );
    let root = download_dir(&fs, &format!("state/store/{}", made[1].archive));
    assert!(package_scripts(&*fs, &root).unwrap().is_empty());
}

// claim: STORE-8
#[test]
fn a_download_with_other_bytes_is_never_extracted() {
    let fs = Arc::new(MemFs::new());
    let home = home(&fs).unwrap();
    let (gdb, zlib) = (gdb(), zlib());
    let packages = [
        locked("gdb-15.1-h0_0.conda", &gdb),
        locked("zlib-1.3-h0_0.tar.bz2", &zlib),
    ];
    // The helper says it downloaded both and names each file by the digest
    // that was asked for; the first holds a valid archive with other bytes.
    let other = modern(
        "gdb-15.1-h0_0",
        &[Item::File("bin/gdb", b"\x7fELF evil", 0o755)],
        &[Item::File("info/index.json", b"{}", 0o644)],
    );
    let spawn = serving(
        &fs,
        &[
            (packages[0].url.clone(), other.clone()),
            (packages[1].url.clone(), zlib),
        ],
    );
    let error = fetch_with(&fs, &spawn, &home, &packages).unwrap_err();
    assert_eq!(error.code(), Some("E0301"), "{error}");
    let PackageError::Store(StoreError::DownloadDigest {
        url,
        expected,
        actual,
        ..
    }) = &error
    else {
        panic!("{error}");
    };
    assert_eq!(url, &packages[0].url);
    assert_eq!(*expected, Sha256::of(&gdb));
    assert_eq!(*actual, Sha256::of(&other));
    // Nothing was extracted or published, and the downloads are gone.
    assert!(objects(&fs).is_empty());
    assert!(staged(&fs).is_empty());
}

#[test]
fn a_mismatch_after_a_good_archive_leaves_only_what_was_verified() {
    let fs = Arc::new(MemFs::new());
    let home = home(&fs).unwrap();
    let (gdb, zlib) = (gdb(), zlib());
    let packages = [
        locked("gdb-15.1-h0_0.conda", &gdb),
        locked("zlib-1.3-h0_0.tar.bz2", &zlib),
    ];
    let spawn = serving(
        &fs,
        &[
            (packages[0].url.clone(), gdb.clone()),
            (packages[1].url.clone(), b"not zlib".to_vec()),
        ],
    );
    let error = fetch_with(&fs, &spawn, &home, &packages).unwrap_err();
    assert_eq!(error.code(), Some("E0301"), "{error}");
    assert_eq!(objects(&fs), [Sha256::of(&gdb).to_string()]);
    assert!(staged(&fs).is_empty());
}

#[test]
fn a_file_the_helper_did_not_write_and_a_helper_that_refuses_are_e0307() {
    let fs = Arc::new(MemFs::new());
    let home = home(&fs).unwrap();
    let gdb = gdb();
    let packages = [locked("gdb-15.1-h0_0.conda", &gdb)];
    let silent = serving(&fs, &[]);
    let error = fetch_with(&fs, &silent, &home, &packages).unwrap_err();
    assert!(matches!(error, PackageError::Missing { .. }), "{error}");
    assert_eq!(error.code(), Some("E0307"));

    let refusing = MemSpawn::new().program(HELPER, |launch| {
        let request = protocol::decode_request(&launch.input).unwrap();
        let response = Response::Error(ErrorResponse {
            attempt: Some(request.attempt()),
            message: "https://conda.anaconda.org/…: 503".into(),
        });
        Status {
            stdout: protocol::encode_response(&response).unwrap(),
            ..Status::exited(1)
        }
    });
    let error = fetch_with(&fs, &refusing, &home, &packages).unwrap_err();
    assert!(
        matches!(error, PackageError::Helper(HelperError::Refused { .. })),
        "{error}"
    );
    assert_eq!(error.code(), Some("E0307"));
    assert!(objects(&fs).is_empty());
    assert!(staged(&fs).is_empty());
}

#[test]
fn a_package_the_store_holds_is_not_downloaded_again() {
    let fs = Arc::new(MemFs::new());
    let home = home(&fs).unwrap();
    let (gdb, zlib) = (gdb(), zlib());
    let first = [locked("gdb-15.1-h0_0.conda", &gdb)];
    let both = [first[0].clone(), locked("zlib-1.3-h0_0.tar.bz2", &zlib)];
    let spawn = serving(
        &fs,
        &[
            (both[0].url.clone(), gdb.clone()),
            (both[1].url.clone(), zlib.clone()),
        ],
    );
    assert_eq!(fetch_with(&fs, &spawn, &home, &first).unwrap().len(), 1);
    // The second tool shares gdb: only zlib is asked for and made.
    let made = fetch_with(&fs, &spawn, &home, &both).unwrap();
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].archive, Sha256::of(&zlib));
    let launches = spawn.launches();
    let Request::Download(second) = protocol::decode_request(&launches[1].input).unwrap() else {
        panic!("not a download");
    };
    assert_eq!(second.archives.len(), 1);
    assert_eq!(second.archives[0].url, both[1].url);
    // With everything present the helper is not started at all.
    let effects = fs.effects();
    assert!(fetch_with(&fs, &spawn, &home, &both).unwrap().is_empty());
    assert_eq!(spawn.launches().len(), 2);
    assert_eq!(fs.effects(), effects);
}

#[test]
fn an_archive_that_is_not_a_conda_package_is_refused_and_removed() {
    let fs = Arc::new(MemFs::new());
    let home = home(&fs).unwrap();
    // A zip without the two tarballs, a tar that escapes, and another format.
    let empty = {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("metadata.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.finish().unwrap().into_inner()
    };
    let mut raw = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(1);
    header.set_mode(0o644);
    header.as_mut_bytes()[..10].copy_from_slice(b"../escape\0");
    header.set_cksum();
    raw.append(&header, &b"x"[..]).unwrap();
    let escaping = legacy_raw(&raw.into_inner().unwrap());
    for (file_name, body, code) in [
        ("empty-1-h0_0.conda", empty, "E0303"),
        ("escape-1-h0_0.tar.bz2", escaping, "E0303"),
        ("tool-1-h0_0.tar.gz", tarball(&[]), "E0306"),
    ] {
        let package = locked(file_name, &body);
        let spawn = serving(&fs, &[(package.url.clone(), body)]);
        let error = fetch_with(&fs, &spawn, &home, &[package]).unwrap_err();
        assert_eq!(error.code(), Some(code), "{file_name}: {error}");
        assert!(objects(&fs).is_empty(), "{file_name}");
        assert!(staged(&fs).is_empty(), "{file_name}");
    }
}

fn legacy_raw(tar: &[u8]) -> Vec<u8> {
    let mut encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    encoder.write_all(tar).unwrap();
    encoder.finish().unwrap()
}
