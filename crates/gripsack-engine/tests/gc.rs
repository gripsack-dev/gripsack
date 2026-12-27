//! Spec: docs/spec/gc.md
//!
//! `grip gc` on a `MemFs`: every kind of root keeps what it names (`GC-3`),
//! the records of `roots/displaced/` and what they name stay, and nothing
//! under `$HOME` is touched (`GC-6`), a hand-written environment root
//! survives (`GC-7`), an unreadable manifest or root stops the collection
//! before anything is deleted (`GC-8`), `--dry-run` writes nothing, and
//! `apply` prunes generations with the same plan and no object, never
//! giving a number twice (`GC-9`).

mod support;

use gripsack_engine::gc::{self, GcError};
use gripsack_engine::port::{Fs, MemFs, MemLocks, Name, Permissions};
use gripsack_engine::store::{Area, Sha256};
use std::path::Path;
use support::deploy::*;
use support::gc::*;

/// Everything below `path`, with what each file holds.
fn snapshot(fs: &MemFs, path: &str) -> Vec<(String, Found)> {
    tree(fs, path)
        .into_iter()
        .map(|entry| {
            let here = found(fs, &entry);
            (entry, here)
        })
        .collect()
}

/// The objects of generation `number`, as its manifest names them.
fn generation_objects(fs: &MemFs, number: u64) -> Vec<Sha256> {
    let bytes = match found(fs, &format!("{STATE}/generations/{number}/manifest")) {
        Found::File(bytes, _) => bytes,
        other => panic!("generation {number}: {other:?}"),
    };
    let generation = gripsack_engine::deploy::generation::Generation::decode(&bytes).unwrap();
    let (mut entries, displaced) = gc::inventory::pins(&generation);
    entries.extend(displaced);
    entries.retain(|digest| held(fs, digest));
    entries
}

fn plan(content: &[u8]) -> Plan {
    Plan::new()
        .link("~/.a", content)
        .copy("~/.b", content, false)
        .block("~/.profile", content)
}

/// A home with `count` generations, each with other contents, and a file
/// of the user's that the first one took over.
fn generations(count: u8) -> MemFs {
    let fs = world();
    write(&fs, &home(".taken"), b"the user's\n", 0o640);
    for number in 1..=count {
        let content = format!("generation {number}\n");
        take_over(
            &fs,
            &plan(content.as_bytes()).copy("~/.taken", b"ours\n", false),
        )
        .unwrap();
    }
    fs.settled()
}

// claim: GC-3
#[test]
fn every_root_kind_pins() {
    let fs = generations(2);
    let roots = MemLocks::new();
    let retained = generation_objects(&fs, 2);
    let pruned_only: Vec<Sha256> = generation_objects(&fs, 1)
        .into_iter()
        .filter(|digest| !retained.contains(digest))
        .collect();
    assert!(
        !pruned_only.is_empty(),
        "generation 1 has objects of its own"
    );
    // The user's file the take-over displaced, under `private/`.
    let displaced = {
        let bytes = match found(&fs, &format!("{STATE}/generations/2/manifest")) {
            Found::File(bytes, _) => bytes,
            other => panic!("{other:?}"),
        };
        let generation = gripsack_engine::deploy::generation::Generation::decode(&bytes).unwrap();
        generation
            .slot("~/.taken")
            .and_then(|slot| slot.displaced)
            .unwrap()
            .object
    };
    // A live project, synced: its root keeps the tool's tree.
    let synced = support::gc::sync(&fs, "/projects/live", None);
    let project = synced.objects[0];
    let live = gripsack_engine::env::roots::project_name(Path::new("/projects/live"), "default")
        .unwrap()
        .as_os_str()
        .to_string_lossy()
        .into_owned();
    // A project whose `gripsack.toml` is gone.
    let gone = publish(&fs, Area::Shared, "g", b"gone project\n");
    root(
        &fs,
        "projects",
        "gone",
        &format!("workspace /projects/gone\nenvironment default\n{gone}\n"),
    );
    // A process that runs, holding the lock of its root, with a Conda
    // prefix whose packages it names only through the prefix.
    let archive = publish(&fs, Area::Shared, "a", b"archive\n");
    let package = publish(&fs, Area::Shared, "t", b"package tree\n");
    let prefix = Sha256::of(b"prefix");
    write(
        &fs,
        &format!("{STATE}/store/{prefix}/conda-meta/gripsack-packages"),
        format!("{archive} {package}\n").as_bytes(),
        0o444,
    );
    let running = publish(&fs, Area::Shared, "r", b"running\n");
    root(&fs, "processes", "7", &format!("{running}\n{prefix}\n"));
    let lock = gripsack_engine::port::Locks::exclusive(&roots, &name("7")).unwrap();
    // A process that ended: its root is not held.
    let ended = publish(&fs, Area::Shared, "e", b"ended\n");
    root(&fs, "processes", "8", &format!("{ended}\n"));
    // An environment root, and the prepared environment it names, whose
    // link resolves into a tree.
    let named = publish(&fs, Area::Shared, "n", b"named by an environment root\n");
    let linked = publish(&fs, Area::Shared, "tool", b"linked from envs/\n");
    let env = Sha256::of(b"env");
    link(
        &fs,
        &format!("{STATE}/envs/{env}/bin/tool"),
        &format!("{STATE}/store/{linked}/tool"),
    );
    root(
        &fs,
        "environments",
        "work",
        &format!("env {env}\n{named}\n"),
    );
    // A record of `roots/displaced/`, under `private/`.
    let kept = publish(&fs, Area::Private, ".kept", b"kept by a record\n");
    record(&fs, "~/.kept", kept);
    // Nothing names these.
    let loose = publish(&fs, Area::Private, "loose", b"loose\n");
    let loose_shared = publish(&fs, Area::Shared, "loose", b"loose and shared\n");

    let report = collect_with(&fs, 1, &roots).unwrap();
    drop(lock);

    assert_eq!(report.pruned, vec![1]);
    assert_eq!(report.ended, 1);
    for digest in retained.iter().chain([
        &displaced, &project, &running, &prefix, &archive, &package, &named, &linked, &kept,
    ]) {
        assert!(held(&fs, digest), "{digest} was deleted");
    }
    for digest in pruned_only
        .iter()
        .chain([&gone, &ended, &loose, &loose_shared])
    {
        assert!(!held(&fs, digest), "{digest} was kept");
    }
    let deleted: Vec<Sha256> = report
        .deleted
        .iter()
        .map(|deleted| deleted.object)
        .collect();
    for digest in [&gone, &ended, &loose, &loose_shared] {
        assert!(deleted.contains(digest), "{digest} is not reported");
    }
    // The root of the process that ended is gone, and so is the one of the
    // project that is gone; every other root stays.
    assert_eq!(names(&fs, &format!("{STATE}/roots/processes")), ["7"]);
    // The project whose `gripsack.toml` is gone is forgotten.
    assert_eq!(report.forgotten, 1);
    let projects = names(&fs, &format!("{STATE}/roots/projects"));
    assert_eq!(projects, [live]);
    assert!(names(&fs, &format!("{STATE}/staging")).is_empty());
    assert_eq!(
        names(&fs, &format!("{STATE}/generations")),
        ["2", "high-water"]
    );
    // The Conda prefix was written by hand and is not its digest's tree,
    // so `whole` is not asked here.
}

// claim: GC-6
#[test]
fn displaced_records_stay() {
    let fs = generations(3);
    let kept = publish(
        &fs,
        Area::Private,
        ".old",
        b"what converge could not put back\n",
    );
    let record = record(&fs, "~/.old", kept);
    let shared = publish(&fs, Area::Shared, ".odd", b"recorded under store/\n");
    let second = self::record(&fs, "~/.odd", shared);
    // A temporary beside a destination, which converge examines and gc
    // never touches.
    write(
        &fs,
        &home(".gripsack.0123456789abcdef"),
        b"half a copy\n",
        0o600,
    );
    let records = snapshot(&fs, &format!("{STATE}/roots/displaced"));
    let before = snapshot(&fs, HOME);

    let report = collect(&fs, 0).unwrap();

    assert_eq!(
        report.pruned,
        vec![1, 2],
        "every generation but the current one"
    );
    assert_eq!(snapshot(&fs, &format!("{STATE}/roots/displaced")), records);
    assert!(matches!(found(&fs, &record), Found::File(..)));
    assert!(matches!(found(&fs, &second), Found::File(..)));
    assert!(held(&fs, &kept) && held(&fs, &shared));
    assert_eq!(snapshot(&fs, HOME), before, "nothing under $HOME changed");
    // What the take-over displaced is carried by the current generation.
    assert!(support::deploy::kept(&fs, b"the user's\n"));
    whole(&fs).unwrap();
}

// claim: GC-7
#[test]
fn a_hand_written_environment_root_survives() {
    let fs = generations(1);
    let tool = publish(&fs, Area::Shared, "tool", b"#!/bin/sh\necho tool\n");
    let script = publish(&fs, Area::Private, "env.sh", b"export A=1\n");
    root(&fs, "environments", "work", &format!("{tool}\n{script}\n"));
    let before = snapshot(&fs, &format!("{STATE}/roots/environments"));
    collect(&fs, 5).unwrap();
    collect(&fs, 0).unwrap();
    assert!(held(&fs, &tool) && held(&fs, &script));
    assert_eq!(
        snapshot(&fs, &format!("{STATE}/roots/environments")),
        before
    );
}

/// The state directory as it is, for "nothing changed".
fn state_tree(fs: &MemFs) -> Vec<(String, Found)> {
    snapshot(fs, STATE)
        .into_iter()
        .filter(|(path, _)| !path.starts_with(&format!("{STATE}/locks")))
        .collect()
}

// claim: GC-8
#[test]
fn what_cannot_be_read_stops_the_collection() {
    let loose = |fs: &MemFs| publish(fs, Area::Private, "loose", b"nothing names it\n");
    // The current generation's manifest is gone.
    let fs = generations(2);
    let digest = loose(&fs);
    remove(&fs, &format!("{STATE}/generations/2/manifest"));
    let before = state_tree(&fs);
    let error = collect(&fs, 1).unwrap_err();
    assert!(
        matches!(error, GcError::Manifest { generation: 2, .. }),
        "{error}"
    );
    assert_eq!(error.code(), "E0602");
    assert_eq!(state_tree(&fs), before);
    assert!(held(&fs, &digest));
    // An older generation's manifest that is not JSON.
    let fs = generations(2);
    write(&fs, &format!("{STATE}/generations/1/manifest"), b"{", 0o600);
    let before = state_tree(&fs);
    assert_eq!(collect(&fs, 1).unwrap_err().code(), "E0602");
    assert_eq!(state_tree(&fs), before);
    // A root of each kind that is not a root file.
    for (kind, text) in [
        ("environments", "the tools of work\n"),
        ("projects", "0123\n"),
        ("projects", &format!("{}\n", Sha256::of(b"no workspace"))),
        ("projects", "workspace /projects/x\nenv 00\n"),
        ("projects", "workspace /projects/x\n"),
        ("displaced", "{\"destination\":"),
    ] {
        let fs = generations(2);
        let digest = loose(&fs);
        root(&fs, kind, "bad", text);
        let before = state_tree(&fs);
        let error = collect(&fs, 1).unwrap_err();
        assert_eq!(error.code(), "E0603", "{kind}: {error}");
        assert!(
            error.to_string().contains(&format!("roots/{kind}/bad")),
            "{error}"
        );
        assert_eq!(state_tree(&fs), before, "{kind}");
        assert!(held(&fs, &digest));
    }
    // A live process root that cannot be parsed stops it too; one whose
    // process ended is not read.
    let fs = generations(2);
    root(&fs, "processes", "3", "not a root\n");
    let roots = MemLocks::new();
    let lock = gripsack_engine::port::Locks::exclusive(&roots, &name("3")).unwrap();
    assert_eq!(collect_with(&fs, 1, &roots).unwrap_err().code(), "E0603");
    drop(lock);
    collect_with(&fs, 1, &roots).unwrap();
    // A record whose write was cut short is what a crash left.
    let fs = generations(1);
    root(&fs, "displaced", "0123.new", "{\"destin");
    collect(&fs, 1).unwrap();
}

#[test]
fn a_dry_run_writes_nothing_and_says_what_collect_does() {
    let fs = generations(3);
    publish(&fs, Area::Private, "loose", b"loose\n");
    root(&fs, "processes", "4", &format!("{}\n", Sha256::of(b"x")));
    let effects = fs.effects();
    let said = preview(&fs, 1).unwrap();
    assert_eq!(fs.effects(), effects, "a preview wrote");
    assert_eq!(said.pruned, vec![1, 2]);
    let done = collect(&fs, 1).unwrap();
    assert_eq!(said, done);
    // Nothing left to do.
    let again = preview(&fs, 1).unwrap();
    assert!(again.pruned.is_empty() && again.deleted.is_empty());
    // No state directory: nothing to delete.
    let empty = MemFs::new();
    assert_eq!(preview(&empty, 1).unwrap(), gc::GcReport::default());
}

/// `apply`'s pruning: the plan with no object.
fn pruned(fs: &MemFs, keep: usize) -> Vec<u64> {
    let state = state(fs).unwrap();
    let held = recovered(fs).unwrap().0;
    gc::prune(&held, keep, fs, &state).unwrap()
}

/// What `store/` and `private/` hold.
fn objects(fs: &MemFs) -> Vec<String> {
    let mut all = names(fs, &format!("{STATE}/store"));
    all.extend(names(fs, &format!("{STATE}/private")));
    all
}

// claim: GC-9
#[test]
fn apply_prunes_generations_and_no_object() {
    let fs = generations(4);
    let before = objects(&fs);
    assert_eq!(pruned(&fs, 2), vec![1, 2]);
    assert_eq!(objects(&fs), before, "apply deletes no object");
    assert_eq!(
        names(&fs, &format!("{STATE}/generations")),
        ["3", "4", "high-water"]
    );
    assert!(names(&fs, &format!("{STATE}/staging")).is_empty());
    // Back to 3, and keep none but the current one: 4 goes, and its number
    // is never given again.
    rollback(&fs, Some(3)).unwrap();
    assert_eq!(pruned(&fs, 0), vec![4]);
    take_over(
        &fs,
        &plan(b"generation 5\n").copy("~/.taken", b"ours\n", false),
    )
    .unwrap();
    assert_eq!(
        names(&fs, &format!("{STATE}/generations")),
        ["3", "5", "high-water"]
    );
    whole(&fs).unwrap();
}

/// `--keep` at least the number of generations prunes nothing, and a
/// second collection right after the first has nothing to do.
#[test]
fn collection_is_idempotent() {
    let fs = generations(3);
    let report = collect(&fs, 3).unwrap();
    assert!(report.pruned.is_empty());
    let effects = fs.effects();
    let again = collect(&fs, 3).unwrap();
    assert!(again.pruned.is_empty() && again.deleted.is_empty());
    // Only the floor and the locks were looked at; nothing was removed.
    assert!(fs.effects() >= effects);
    whole(&fs).unwrap();
}

/// `grip gc` with `keep` in the world of `support::env`.
fn collect_env(world: &support::env::World, keep: usize) -> gc::GcReport {
    use gripsack_engine::deploy::{DeployCaps, lifecycle, recover};
    let home = Path::new("/home/u");
    let caps = DeployCaps {
        fs: &world.fs,
        spawn: &world.spawn,
        state: &world.state,
        host: &world.host,
        home,
        workspace: home,
    };
    let held = lifecycle(&world.locks).unwrap();
    let (settled, _) = recover(&held, &world.locks, &caps).unwrap();
    gc::collect(
        &settled,
        keep,
        &gc::GcCaps {
            fs: &world.fs,
            state: &world.state,
            locks: &world.locks,
            roots: &world.roots,
        },
    )
    .unwrap()
}

// claim: GC-10
#[test]
fn a_synced_project_keeps_its_tools_until_its_file_goes() {
    use gripsack_engine::env::roots::project_name;
    use support::env::{MANIFEST, WORKSPACE, resolved};
    let world = support::env::World::new();
    let manifest = format!("{WORKSPACE}/gripsack.toml");
    write(&world.fs, &manifest, MANIFEST.as_bytes(), 0o644);
    let root_of = |env: &str| {
        project_name(Path::new(WORKSPACE), env)
            .unwrap()
            .as_os_str()
            .to_string_lossy()
            .into_owned()
    };
    let (default, cpp) = (root_of("default"), root_of("cpp"));
    // Two environments of one project: a root each.
    let plain = gripsack_engine::env::sync(&resolved(None), &world.sync_caps()).unwrap();
    let both = gripsack_engine::env::sync(&resolved(Some("cpp")), &world.sync_caps()).unwrap();
    let mut wanted = vec![default.clone(), cpp.clone()];
    wanted.sort();
    assert_eq!(world.names("roots/projects"), wanted);
    let text = world.text("roots/projects", &cpp);
    assert!(
        text.starts_with(&format!(
            "workspace {WORKSPACE}\nenvironment cpp\nenv {}\n",
            both.digest
        )),
        "{text}"
    );
    // A second sync with nothing new writes nothing.
    let effects = world.fs.effects();
    gripsack_engine::env::sync(&resolved(Some("cpp")), &world.sync_caps()).unwrap();
    assert_eq!(world.fs.effects(), effects);
    // A write a crash cut short.
    let fresh = Name::new(format!("{cpp}.new0")).unwrap();
    let mut file = world
        .fs
        .create_file(world.state.projects(), &fresh, Permissions::new(0o600))
        .unwrap();
    world.fs.write(&mut file, b"workspace /hom").unwrap();

    // Both environments survive, whichever was synced last.
    let stored = world.names("store");
    assert_eq!(stored.len(), 2, "tool and gcc");
    let report = collect_env(&world, 0);
    assert!(report.deleted.is_empty(), "{report:?}");
    assert_eq!(report.forgotten, 1, "the cut write goes");
    assert_eq!(world.names("store"), stored);
    assert_eq!(world.names("roots/projects"), wanted);
    assert!(
        plain
            .objects
            .iter()
            .chain(&both.objects)
            .all(|object| stored.contains(&object.to_string()))
    );

    // `cpp` is no longer declared: its root goes, and `gcc` with it; the
    // default environment keeps `tool`.
    let without = MANIFEST.split("[environments.cpp.tools]").next().unwrap();
    write(&world.fs, &manifest, without.as_bytes(), 0o644);
    let report = collect_env(&world, 0);
    assert_eq!(report.forgotten, 1);
    assert_eq!(report.deleted.len(), 1);
    assert_eq!(
        world.names("roots/projects"),
        std::slice::from_ref(&default)
    );
    let kept: Vec<String> = plain.objects.iter().map(ToString::to_string).collect();
    assert_eq!(world.names("store"), kept);

    // A file `gc` cannot read stops it, and nothing goes.
    write(&world.fs, &manifest, b"[tools\n", 0o644);
    let error = {
        use gripsack_engine::deploy::{DeployCaps, lifecycle, recover};
        let home = Path::new("/home/u");
        let caps = DeployCaps {
            fs: &world.fs,
            spawn: &world.spawn,
            state: &world.state,
            host: &world.host,
            home,
            workspace: home,
        };
        let held = lifecycle(&world.locks).unwrap();
        let (settled, _) = recover(&held, &world.locks, &caps).unwrap();
        gc::collect(
            &settled,
            0,
            &gc::GcCaps {
                fs: &world.fs,
                state: &world.state,
                locks: &world.locks,
                roots: &world.roots,
            },
        )
        .unwrap_err()
    };
    assert_eq!(error.code(), "E0603", "{error}");
    assert_eq!(world.names("store"), kept);

    // The project is gone: its root keeps nothing, and goes.
    remove(&world.fs, &manifest);
    let report = collect_env(&world, 0);
    assert_eq!(report.forgotten, 1);
    assert!(world.names("store").is_empty());
    assert!(world.names("roots/projects").is_empty());
}

// claim: GC-11
#[test]
fn an_environment_no_live_root_names_goes() {
    use gripsack_engine::port::Locks;
    use support::env::{MANIFEST, STATE as ENV_STATE, WORKSPACE, resolved};
    let world = support::env::World::new();
    let manifest = format!("{WORKSPACE}/gripsack.toml");
    write(&world.fs, &manifest, MANIFEST.as_bytes(), 0o644);
    let plain = gripsack_engine::env::sync(&resolved(None), &world.sync_caps()).unwrap();
    let both = gripsack_engine::env::sync(&resolved(Some("cpp")), &world.sync_caps()).unwrap();
    let (plain, both) = (plain.digest.to_string(), both.digest.to_string());
    // An environment a hand-written root names, one a running process
    // names, one nothing names, and a name under `envs/` that is no digest.
    let [named, running, stale] =
        [&b"named"[..], b"running", b"stale"].map(|text| Sha256::of(text).to_string());
    for env in [&named, &running, &stale] {
        link(
            &world.fs,
            &format!("{ENV_STATE}/envs/{env}/bin/tool"),
            "/nowhere",
        );
    }
    write(
        &world.fs,
        &format!("{ENV_STATE}/envs/notes"),
        b"mine\n",
        0o600,
    );
    let root = |kind: &str, file: &str, text: String| {
        write(
            &world.fs,
            &format!("{ENV_STATE}/roots/{kind}/{file}"),
            text.as_bytes(),
            0o600,
        );
    };
    root("environments", "work", format!("env {named}\n"));
    root("processes", "7", format!("env {running}\n"));
    let process = world.roots.exclusive(&name("7")).unwrap();
    let sorted = |mut names: Vec<String>| {
        names.sort();
        names
    };
    let prepared = || sorted(world.names("envs"));

    // `--dry-run` says so and removes nothing.
    let dry = gc::preview(
        0,
        &world.fs,
        Path::new(ENV_STATE),
        &world.locks,
        &world.roots,
    )
    .unwrap();
    let said = |report: &gc::GcReport| -> Vec<String> {
        report
            .environments
            .iter()
            .map(ToString::to_string)
            .collect()
    };
    assert_eq!(said(&dry), std::slice::from_ref(&stale));
    assert_eq!(prepared().len(), 6);

    // Only the one nothing names goes, by a rename into `staging/`.
    let report = collect_env(&world, 0);
    assert_eq!(said(&report), std::slice::from_ref(&stale));
    assert!(report.deleted.is_empty(), "{report:?}");
    assert_eq!(
        prepared(),
        sorted(vec![
            plain.clone(),
            both.clone(),
            named.clone(),
            running.clone(),
            "notes".into()
        ])
    );
    assert!(world.names("staging").is_empty());

    // `cpp` is no longer declared: its environment goes with its root.
    let without = MANIFEST.split("[environments.cpp.tools]").next().unwrap();
    write(&world.fs, &manifest, without.as_bytes(), 0o644);
    assert_eq!(said(&collect_env(&world, 0)), [both]);
    // The process ended.
    drop(process);
    assert_eq!(said(&collect_env(&world, 0)), [running]);
    // The project is gone; the hand-written root still keeps its own.
    remove(&world.fs, &manifest);
    assert_eq!(said(&collect_env(&world, 0)), [plain]);
    assert_eq!(prepared(), sorted(vec![named, "notes".into()]));
    assert!(collect_env(&world, 0).environments.is_empty());
}

/// An external link's target is text, never a root (#613): a target that
/// spells `store/HEX` keeps nothing, while the link's own descriptor stays
/// as long as a generation names it.
// claim: GC-12
#[test]
fn external_target_is_not_a_root() {
    let fs = world();
    let unrooted = publish(&fs, Area::Shared, "tool", b"#!/bin/sh\n");
    let target = format!("/elsewhere/store/{unrooted}/tool");
    apply(&fs, &Plan::new().external("~/.local/bin/tool", &target)).unwrap();
    let mut descriptor = generation_objects(&fs, 1);
    descriptor.dedup();
    assert_eq!(descriptor.len(), 1, "{descriptor:?}");
    collect(&fs, 0).unwrap();
    assert!(!held(&fs, &unrooted), "a target pinned {unrooted}");
    assert!(held(&fs, &descriptor[0]), "the descriptor was collected");
    assert_eq!(
        found(&fs, &home(".local/bin/tool")),
        stable(".local/bin/tool")
    );
}

#[test]
fn space_reporting_distinguishes_logical_and_reclaimable_bytes() {
    use gripsack_engine::gc::AllocationEstimate;
    use gripsack_engine::port::FsRead;

    let fs = world();
    apply(&fs, &Plan::new()).unwrap();
    let payload = vec![b'x'; 64 * 1024];
    let payload_len = payload.len() as u64;

    // Two disposable objects sharing one file inode by hard link.
    let first = Sha256::of(b"shared-object-1");
    let second = Sha256::of(b"shared-object-2");
    let store_dir = dir(&fs, &format!("{STATE}/store")).unwrap();
    fs.create_dir(&store_dir, &first.name().unwrap(), Permissions::new(0o755))
        .unwrap();
    fs.create_dir(&store_dir, &second.name().unwrap(), Permissions::new(0o755))
        .unwrap();
    let d1 = fs.open_dir(&store_dir, &first.name().unwrap()).unwrap();
    let d2 = fs.open_dir(&store_dir, &second.name().unwrap()).unwrap();
    let mut f1 = fs
        .create_file(&d1, &name("blob"), Permissions::new(0o444))
        .unwrap();
    fs.write(&mut f1, &payload).unwrap();
    fs.hard_link(&d1, &name("blob"), &d2, &name("blob"))
        .unwrap();

    // Keep the first rooted: deleting the second reclaims nothing.
    write(
        &fs,
        &format!("{STATE}/roots/environments/keep"),
        format!("{first}\n").as_bytes(),
        0o600,
    );
    let one = preview(&fs, 1).unwrap();
    assert_eq!(one.deleted.len(), 1);
    assert_eq!(one.deleted[0].object, second);
    assert_eq!(one.logical_bytes(), payload_len);
    assert_eq!(one.reclaimable_bytes, AllocationEstimate::Bytes(0));

    // Drop the root so both objects are scheduled: logical is 2x, reclaimable is 1x.
    remove(&fs, &format!("{STATE}/roots/environments/keep"));
    let both = preview(&fs, 1).unwrap();
    assert_eq!(both.deleted.len(), 2);
    assert_eq!(both.logical_bytes(), 2 * payload_len);
    assert_eq!(
        both.reclaimable_bytes,
        AllocationEstimate::Bytes(payload_len)
    );

    // With unavailable allocation metadata, deletion set is identical and
    // reclaimable is reported as unknown.
    fs.hide_allocation_metadata(true);
    let unknown = preview(&fs, 1).unwrap();
    assert_eq!(unknown.deleted, both.deleted);
    assert_eq!(unknown.logical_bytes(), 2 * payload_len);
    assert_eq!(unknown.reclaimable_bytes, AllocationEstimate::Unknown);
    fs.hide_allocation_metadata(false);

    // An external hard link outside the deletion set keeps the inode alive.
    let home_dir = dir(&fs, HOME).unwrap();
    fs.hard_link(&d1, &name("blob"), &home_dir, &name("outside-link"))
        .unwrap();
    let pinned_outside = preview(&fs, 1).unwrap();
    assert_eq!(pinned_outside.deleted.len(), 2);
    assert_eq!(pinned_outside.logical_bytes(), 2 * payload_len);
    assert_eq!(
        pinned_outside.reclaimable_bytes,
        AllocationEstimate::Bytes(0)
    );
    fs.unlink(&home_dir, &name("outside-link")).unwrap();

    // Independent copies of equal bytes count both allocations.
    let copy_a = publish(&fs, Area::Private, "a", &payload);
    let copy_b = publish(&fs, Area::Private, "b", &payload);
    let all = preview(&fs, 1).unwrap();
    assert_eq!(all.deleted.len(), 4);
    assert!(all.deleted.iter().any(|d| d.object == copy_a));
    assert!(all.deleted.iter().any(|d| d.object == copy_b));
    assert_eq!(all.logical_bytes(), 4 * payload_len);
    assert_eq!(
        all.reclaimable_bytes,
        AllocationEstimate::Bytes(3 * payload_len)
    );
}
