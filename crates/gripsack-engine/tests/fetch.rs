//! Spec: docs/spec/store.md
//!
//! The fetch driver against the fakes: what reaches the store, and what a
//! refused download, archive or effect leaves behind.

mod support;

use gripsack_engine::fetch::download::Fetch;
use gripsack_engine::port::{Errno, FsRead, MemFs, MemNet, NetError};
use gripsack_engine::store::{Area, Sha256, StoreError, object};
use std::time::Duration;
use support::{Item, URL, complete, fetch_in, finished, home, mode, name, objects, staged};

fn serving(body: &[u8]) -> MemNet {
    MemNet::new().serve(URL, body)
}

/// A refusal with `code` that left nothing in `store/` and `staging/`.
fn refused(result: Result<Sha256, StoreError>, code: &str, fs: &MemFs) {
    let error = result.unwrap_err();
    assert_eq!(error.code(), Some(code), "{error}");
    assert!(objects(fs).is_empty(), "{error}");
    assert!(staged(fs).is_empty(), "{error}");
}

// claim: STORE-8
#[test]
fn mismatch_stops() {
    let fs = MemFs::new();
    let home = home(&fs).unwrap();
    let body = support::tool();
    let net = serving(&body);
    let before = fs.effects();
    let lock = Fetch::direct(URL, Sha256::of(b"other bytes"));
    let result = fetch_in(&fs, &net, &home, &lock, None);
    let Err(StoreError::DownloadDigest {
        expected, actual, ..
    }) = &result
    else {
        panic!("{result:?}");
    };
    assert_eq!(*expected, Sha256::of(b"other bytes"));
    assert_eq!(*actual, Sha256::of(&body));
    refused(result, "E0301", &fs);
    // Not one effect: nothing was staged, so nothing was unpacked.
    assert_eq!(fs.effects(), before);
}

#[test]
fn an_archive_becomes_one_sealed_object_named_by_its_tree() {
    let fs = MemFs::new();
    let home = home(&fs).unwrap();
    let body = support::tool();
    let digest = fetch_in(&fs, &serving(&body), &home, &support::request(&body), None).unwrap();
    assert_eq!(objects(&fs), [digest.to_string()]);
    assert!(staged(&fs).is_empty());
    finished(&fs).unwrap();
    assert!(object::verify(&digest, Area::Shared, &home, &fs).unwrap());
    // By its kind, whatever the archive said: 4775 and 0600 there.
    assert_eq!(mode(&fs, &format!("{digest}/bin/tool")), 0o555);
    assert_eq!(mode(&fs, &format!("{digest}/README")), 0o444);
    assert_eq!(mode(&fs, &format!("{digest}/bin")), 0o555);
}

#[test]
fn a_tree_the_store_holds_is_not_requested() {
    let fs = MemFs::new();
    let home = home(&fs).unwrap();
    let body = support::tool();
    let net = serving(&body);
    let lock = support::request(&body);
    let digest = fetch_in(&fs, &net, &home, &lock, None).unwrap();
    let before = fs.effects();
    assert_eq!(
        fetch_in(&fs, &net, &home, &lock, Some(&digest)).unwrap(),
        digest
    );
    assert_eq!(net.requests().len(), 1);
    assert_eq!(fs.effects(), before);
}

#[test]
fn the_same_tree_again_keeps_the_object_that_is_there() {
    let fs = MemFs::new();
    let home = home(&fs).unwrap();
    let body = support::tool();
    let net = serving(&body);
    let lock = support::request(&body);
    let digest = fetch_in(&fs, &net, &home, &lock, None).unwrap();
    let first = fs.metadata(home.store(), &digest.name().unwrap()).unwrap();
    // While locking there is no tree digest yet, so the bytes come again.
    assert_eq!(fetch_in(&fs, &net, &home, &lock, None).unwrap(), digest);
    let second = fs.metadata(home.store(), &digest.name().unwrap()).unwrap();
    assert_eq!(first, second);
    assert_eq!(objects(&fs), [digest.to_string()]);
    assert!(staged(&fs).is_empty());
    finished(&fs).unwrap();
}

#[test]
fn a_tree_the_lock_does_not_name_is_not_published() {
    let fs = MemFs::new();
    let home = home(&fs).unwrap();
    let body = support::tool();
    let other = Sha256::of(b"another tree");
    let result = fetch_in(
        &fs,
        &serving(&body),
        &home,
        &support::request(&body),
        Some(&other),
    );
    refused(result, "E0302", &fs);
}

#[test]
fn a_refused_archive_leaves_nothing() {
    let fs = MemFs::new();
    let home = home(&fs).unwrap();
    // A file, then a link out of the tree: the first was already written.
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(1);
    header.set_mode(0o644);
    builder.append_data(&mut header, "d/a", &b"a"[..]).unwrap();
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_size(0);
    builder
        .append_link(&mut header, "d/out", "../../x")
        .unwrap();
    let body = builder.into_inner().unwrap();
    let result = fetch_in(&fs, &serving(&body), &home, &support::request(&body), None);
    refused(result, "E0303", &fs);
}

#[test]
fn a_failed_request_is_reported_and_stages_nothing() {
    let fs = MemFs::new();
    let home = home(&fs).unwrap();
    let body = support::tool();
    let lock = support::request(&body);
    refused(
        fetch_in(&fs, &MemNet::new(), &home, &lock, None),
        "E0305",
        &fs,
    );
    let net = serving(&body);
    net.fail_next(NetError::TimedOut);
    refused(fetch_in(&fs, &net, &home, &lock, None), "E0305", &fs);
    let plain = Fetch::direct("http://github.com/o/r/tool.tar", Sha256::of(&body));
    refused(fetch_in(&fs, &net, &home, &plain, None), "E0305", &fs);
    // The limits reach `Net`: no time, no body.
    let caps = gripsack_engine::fetch::FetchCaps {
        fs: &fs,
        net: &net,
        spool: &gripsack_engine::port::MemSpool::new(),
        home: &home,
        limits: Default::default(),
        time: Duration::ZERO,
        mirrors: &[],
    };
    refused(
        gripsack_engine::fetch::fetch(&lock, None, &caps),
        "E0305",
        &fs,
    );
}

#[test]
fn a_bare_download_is_the_tree_of_one_file_under_its_url_name() {
    let fs = MemFs::new();
    let home = home(&fs).unwrap();
    let body = b"#!/bin/sh\necho hi\n";
    let url = "https://h.test/dl/my%20tool?download=1";
    let net = MemNet::new().serve(url, body.as_slice());
    let lock = Fetch::direct(url, Sha256::of(body));
    let digest = fetch_in(&fs, &net, &home, &lock, None).unwrap();
    let root = fs.open_dir(home.store(), &digest.name().unwrap()).unwrap();
    assert_eq!(fs.read_dir(&root).unwrap(), [name("my tool")]);
    assert_eq!(fs.read(&root, &name("my tool")).unwrap(), body);
    assert_eq!(mode(&fs, &format!("{digest}/my tool")), 0o555);
    finished(&fs).unwrap();
}

#[test]
fn one_file_is_stored_under_its_name_and_its_kind() {
    let fs = MemFs::new();
    let home = home(&fs).unwrap();
    let put = |file: &str, bits: u32| {
        let source = gripsack_engine::port::Permissions::new(bits);
        object::put_file(&name(file), b"bytes", source, Area::Shared, &home, &fs).unwrap()
    };
    let plain = put("a.ttf", 0o644);
    assert_eq!(put("a.ttf", 0o600), plain);
    assert_eq!(put("a.ttf", 0o664), plain);
    let executable = put("a.ttf", 0o755);
    assert_eq!(put("a.ttf", 0o100), executable);
    let renamed = put("b.ttf", 0o644);
    assert_eq!(objects(&fs).len(), 3);
    assert_eq!(mode(&fs, &format!("{plain}/a.ttf")), 0o444);
    assert_eq!(mode(&fs, &format!("{executable}/a.ttf")), 0o555);
    assert_eq!(mode(&fs, &format!("{renamed}/b.ttf")), 0o444);
    assert!(staged(&fs).is_empty());
    finished(&fs).unwrap();
}

/// D-0060: the same file under the root its referrer names. What only its
/// owner reads is an object of `private/`, sealed and named like any other,
/// and `store/` never holds it.
#[test]
fn a_private_object_is_kept_out_of_the_shared_root() {
    let fs = MemFs::new();
    let home = home(&fs).unwrap();
    let source = gripsack_engine::port::Permissions::new(0o600);
    let put = |area| object::put_file(&name("config"), b"token", source, area, &home, &fs).unwrap();
    let kept = put(Area::Private);
    assert!(objects(&fs).is_empty());
    assert!(object::present(&kept, Area::Private, &home, &fs).unwrap());
    assert!(!object::present(&kept, Area::Shared, &home, &fs).unwrap());
    assert!(object::verify(&kept, Area::Private, &home, &fs).unwrap());
    let root = fs.open_dir(home.private(), &kept.name().unwrap()).unwrap();
    assert_eq!(fs.read_dir(&root).unwrap(), [name("config")]);
    let sealed =
        |dir, at: &gripsack_engine::port::Name| fs.metadata(dir, at).unwrap().permissions.bits();
    assert_eq!(sealed(home.private(), &kept.name().unwrap()), 0o555);
    assert_eq!(sealed(&root, &name("config")), 0o444);
    // Published again, and under the other root: one digest, two objects.
    assert_eq!(put(Area::Private), kept);
    assert_eq!(put(Area::Shared), kept);
    assert_eq!(objects(&fs), [kept.to_string()]);
    assert!(staged(&fs).is_empty());
    finished(&fs).unwrap();
}

#[test]
fn a_download_carries_a_token_only_to_an_api() {
    let fs = MemFs::new();
    let home = home(&fs).unwrap();
    let body = support::tool();
    let api = "https://ghe.corp.example/api/v3/repos/o/r/releases/assets/7";
    let net = serving(&body)
        .serve(api, body.as_slice())
        .token("https://api.github.com/")
        .token("https://ghe.corp.example/api/v3/");
    fetch_in(&fs, &net, &home, &support::request(&body), None).unwrap();
    assert!(net.authorized().is_empty());
    let hosted = Fetch::direct(api, Sha256::of(&body));
    fetch_in(&fs, &net, &home, &hosted, None).unwrap();
    assert_eq!(net.authorized(), [(api.to_owned(), 1)]);
}

/// Every effect of a fetch, failed once: the fetch reports it, the store
/// holds no object or a complete one, and the next fetch finishes.
#[test]
fn a_failed_effect_leaves_no_object_or_a_complete_one() {
    let body = support::tarball(&[
        Item::Dir("empty", 0o700),
        Item::File("bin/tool", b"\x7fELF tool", 0o755),
        Item::Link("bin/t", "tool"),
    ]);
    let net = serving(&body);
    let lock = support::request(&body);
    let initial = MemFs::new();
    home(&initial).unwrap();
    let first = initial.effects();
    let clean = initial.snapshot();
    let digest = fetch_in(&clean, &net, &home(&clean).unwrap(), &lock, None).unwrap();
    let last = clean.effects();
    assert!(last > first + 10);
    for effect in first..last {
        let fs = initial.snapshot();
        let home = home(&fs).unwrap();
        fs.fail_at(effect, Errno::IO);
        let failed = fetch_in(&fs, &net, &home, &lock, Some(&digest));
        assert!(
            matches!(failed, Err(StoreError::Io(_))),
            "effect {effect}: {failed:?}"
        );
        complete(&fs).unwrap_or_else(|failure| panic!("effect {effect}: {failure}"));
        assert_eq!(
            fetch_in(&fs, &net, &home, &lock, Some(&digest)).unwrap(),
            digest
        );
        finished(&fs).unwrap_or_else(|failure| panic!("effect {effect}: {failure}"));
        assert_eq!(objects(&fs), [digest.to_string()]);
    }
}

/// The two parts served as the lock pinned them.
fn serving_parts() -> MemNet {
    MemNet::new()
        .serve(support::FONT_URL, support::font())
        .serve(support::PACKAGE_URL, support::package())
}

#[test]
fn parts_become_one_tree_at_their_paths() {
    let fs = MemFs::new();
    let home = home(&fs).unwrap();
    let digest = support::parts_in(&fs, &serving_parts(), &home, &support::parts(), None).unwrap();
    assert_eq!(objects(&fs), [digest.to_string()]);
    assert!(staged(&fs).is_empty());
    finished(&fs).unwrap();
    assert!(object::verify(&digest, Area::Shared, &home, &fs).unwrap());
    // The bare font at its path, plain; the archive as the directory there.
    assert_eq!(mode(&fs, &format!("{digest}/fonts/Regular.ttf")), 0o444);
    assert_eq!(mode(&fs, &format!("{digest}/fonts")), 0o555);
    assert_eq!(mode(&fs, &format!("{digest}/packages/pkg/lib.typ")), 0o444);
    assert_eq!(
        mode(&fs, &format!("{digest}/packages/pkg/doc/README")),
        0o444
    );
    // The order the parts are given in does not reach the tree.
    let again = MemFs::new();
    let mut reversed = support::parts();
    reversed.reverse();
    assert_eq!(
        support::parts_in(
            &again,
            &serving_parts(),
            &support::home(&again).unwrap(),
            &reversed,
            None
        )
        .unwrap(),
        digest
    );
    // A tree the store holds is not requested again.
    let net = serving_parts();
    assert_eq!(
        support::parts_in(&fs, &net, &home, &support::parts(), Some(&digest)).unwrap(),
        digest
    );
    assert!(net.requests().is_empty());
}

// claim: STORE-17
#[test]
fn part_with_wrong_bytes_is_refused() {
    let clean = MemFs::new();
    let digest = support::parts_in(
        &clean,
        &serving_parts(),
        &home(&clean).unwrap(),
        &support::parts(),
        None,
    )
    .unwrap();
    // Upstream serves other bytes for the second part: it is refused
    // before it is unpacked, and no object of the tool is published, also
    // with the first part already unpacked.
    let net = MemNet::new()
        .serve(support::FONT_URL, support::font())
        .serve(support::PACKAGE_URL, b"other bytes");
    for tree in [Some(&digest), None] {
        let fs = MemFs::new();
        let home = home(&fs).unwrap();
        refused(
            support::parts_in(&fs, &net, &home, &support::parts(), tree),
            "E0301",
            &fs,
        );
    }
    // Parts that are each right but assemble to another tree than the lock
    // names are not published either.
    let fs = MemFs::new();
    let home = support::home(&fs).unwrap();
    refused(
        support::parts_in(
            &fs,
            &serving_parts(),
            &home,
            &support::parts(),
            Some(&Sha256::of(b"x")),
        ),
        "E0302",
        &fs,
    );
    // Paths that clash are refused before anything is requested.
    let fs = MemFs::new();
    let home = support::home(&fs).unwrap();
    let net = serving_parts();
    let clash = vec![
        support::part("Fonts", support::FONT_URL, &support::font()),
        support::part("fonts/x", support::PACKAGE_URL, &support::package()),
    ];
    assert!(support::parts_in(&fs, &net, &home, &clash, None).is_err());
    assert!(net.requests().is_empty());
    assert!(objects(&fs).is_empty());
}
