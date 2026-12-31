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

// claim: GC-13
#[test]
fn launcher_pins_its_inputs() {
    use gripsack_engine::deploy::generation::{FORMAT, Generation, Mode, Slot};
    use gripsack_engine::port::FsRead;
    use gripsack_engine::store::launcher::materialize;
    use gripsack_engine::store::object;
    use gripsack_manifest::lock::{
        Lock, LockedLaunch, LockedLaunchArg, LockedLaunchProgram, LockedTool, Platform,
    };
    use gripsack_manifest::model::Source;
    use gripsack_manifest::names::{CommandName, HttpsUrl, RelPath, ToolName};
    use gripsack_manifest::resolve::{HostFacts, resolve};
    use std::collections::BTreeMap;

    let fs = MemFs::new();
    let state = state(&fs).unwrap();
    let home = state.home();
    let state_path = Path::new(STATE);
    let ws_path = Path::new("/ws");

    // Publish two interpreter tool trees (`v1`, `v2`), one server tree, and
    // one Conda prefix with a package (verifying cache prefix is outside store).
    let publish_tree = |entries: &[(&str, &[u8], u32)]| -> Sha256 {
        let staged = object::stage(home, &fs).unwrap();
        for (rel, bytes, mode) in entries {
            let parts: Vec<&str> = rel.split('/').collect();
            let mut cur = fs.open_dir(home.staging(), staged.name()).unwrap();
            for dir_part in &parts[..parts.len() - 1] {
                let dname = name(dir_part);
                if fs.metadata(&cur, &dname).is_err() {
                    fs.create_dir(&cur, &dname, Permissions::new(0o755))
                        .unwrap();
                }
                cur = fs.open_dir(&cur, &dname).unwrap();
            }
            let mut f = fs
                .create_file(&cur, &name(parts[parts.len() - 1]), Permissions::new(*mode))
                .unwrap();
            fs.write(&mut f, bytes).unwrap();
        }
        let sealed = object::seal(staged, None, home, &fs).unwrap();
        object::publish(sealed, Area::Shared, home, &fs).unwrap()
    };

    let rt_v1 = publish_tree(&[("bin/node", b"#!/bin/sh\necho node-v1\n", 0o755)]);
    let rt_v2 = publish_tree(&[("bin/node", b"#!/bin/sh\necho node-v2\n", 0o755)]);
    let srv_tree = publish_tree(&[("lib/tsserver.js", b"console.log('ts')\n", 0o644)]);
    // Conda package + prefix recording it in `conda-meta/gripsack-packages`.
    let pkg_sha = publish_tree(&[("bin/python3", b"#!/bin/sh\necho py\n", 0o755)]);
    let pkg_record = format!("{pkg_sha} {pkg_sha}\n");
    let py_prefix = publish_tree(&[
        ("bin/python3", b"#!/bin/sh\necho py\n", 0o755),
        ("conda-meta/gripsack-packages", pkg_record.as_bytes(), 0o644),
    ]);

    let manifest_text = r#"
[tools]
runtime = { url = "https://example.org/rt.tar.gz", bin = [] }
server = { url = "https://example.org/srv.tar.gz", bin = [{ tsserver = { run = [{ tool = "runtime", path = "bin/node" }, { path = "lib/tsserver.js" }] } }] }
python = { url = "https://example.org/py.tar.gz", bin = [{ py = { run = [{ path = "bin/python3" }, "-I", "-X", { home = ".cache/grip-py", prefix = "pycache_prefix=" }] } }] }
"#;
    let mut sources = gripsack_manifest::diag::Sources::new();
    let manifest =
        gripsack_manifest::read(sources.add("gripsack.toml", manifest_text), manifest_text)
            .unwrap();

    let make_env = |rt_tree: Sha256| {
        let rt_name = ToolName::new("runtime").unwrap();
        let srv_name = ToolName::new("server").unwrap();
        let py_name = ToolName::new("python").unwrap();
        let to_msha = |s: Sha256| gripsack_manifest::names::Sha256::from_bytes(*s.as_bytes());
        let mut srv_launch = BTreeMap::new();
        srv_launch.insert(
            CommandName::new("tsserver").unwrap(),
            LockedLaunch {
                program: LockedLaunchProgram {
                    tool: rt_name.clone(),
                    path: RelPath::new("bin/node").unwrap(),
                },
                args: vec![LockedLaunchArg::Path {
                    tool: srv_name.clone(),
                    path: RelPath::new("lib/tsserver.js").unwrap(),
                    prefix: None,
                }],
            },
        );
        let mut py_launch = BTreeMap::new();
        py_launch.insert(
            CommandName::new("py").unwrap(),
            LockedLaunch {
                program: LockedLaunchProgram {
                    tool: py_name.clone(),
                    path: RelPath::new("bin/python3").unwrap(),
                },
                args: vec![
                    LockedLaunchArg::Literal("-I".to_owned()),
                    LockedLaunchArg::Literal("-X".to_owned()),
                    LockedLaunchArg::Home {
                        path: RelPath::new(".cache/grip-py").unwrap(),
                        prefix: Some("pycache_prefix=".to_owned()),
                    },
                ],
            },
        );
        let lock = Lock {
            tools: vec![
                LockedTool {
                    name: py_name.clone(),
                    source: Source::Url(HttpsUrl::new("https://example.org/py.tar.gz").unwrap()),
                    requirement: None,
                    spec: support::env::spec_of(&manifest, py_name.as_str()),
                    version: String::new(),
                    inferred: Vec::new(),
                    channels: Vec::new(),
                    platform: Platform {
                        url: Some(HttpsUrl::new("https://example.org/py.tar.gz").unwrap()),
                        sha256: Some(to_msha(py_prefix)),
                        tree: Some(to_msha(py_prefix)),
                        strip: Some(0),
                        launch: py_launch,
                        ..Platform::default()
                    },
                    trust: Some(gripsack_manifest::lock::Trust::MirrorTofu),
                    siblings: Vec::new(),
                    raw: None,
                },
                LockedTool {
                    name: rt_name.clone(),
                    source: Source::Url(HttpsUrl::new("https://example.org/rt.tar.gz").unwrap()),
                    requirement: None,
                    spec: support::env::spec_of(&manifest, rt_name.as_str()),
                    version: String::new(),
                    inferred: Vec::new(),
                    channels: Vec::new(),
                    platform: Platform {
                        url: Some(HttpsUrl::new("https://example.org/rt.tar.gz").unwrap()),
                        sha256: Some(to_msha(rt_tree)),
                        tree: Some(to_msha(rt_tree)),
                        strip: Some(0),
                        ..Platform::default()
                    },
                    trust: Some(gripsack_manifest::lock::Trust::MirrorTofu),
                    siblings: Vec::new(),
                    raw: None,
                },
                LockedTool {
                    name: srv_name.clone(),
                    source: Source::Url(HttpsUrl::new("https://example.org/srv.tar.gz").unwrap()),
                    requirement: None,
                    spec: support::env::spec_of(&manifest, srv_name.as_str()),
                    version: String::new(),
                    inferred: Vec::new(),
                    channels: Vec::new(),
                    platform: Platform {
                        url: Some(HttpsUrl::new("https://example.org/srv.tar.gz").unwrap()),
                        sha256: Some(to_msha(srv_tree)),
                        tree: Some(to_msha(srv_tree)),
                        strip: Some(0),
                        launch: srv_launch,
                        ..Platform::default()
                    },
                    trust: Some(gripsack_manifest::lock::Trust::MirrorTofu),
                    siblings: Vec::new(),
                    raw: None,
                },
            ],
            ..Lock::default()
        };
        resolve(&manifest, &lock, None, &HostFacts::default()).unwrap()
    };

    let env1 = make_env(rt_v1);
    let env2 = make_env(rt_v2);
    let ts_cmd = CommandName::new("tsserver").unwrap();
    let py_cmd = CommandName::new("py").unwrap();

    let (ts_l1, ts_p1) = materialize(
        &fs,
        home,
        state_path,
        ws_path,
        &ts_cmd,
        env1.launchers.get(&ts_cmd).unwrap(),
        &env1.tools,
    )
    .unwrap();
    let (ts_l2, ts_p2) = materialize(
        &fs,
        home,
        state_path,
        ws_path,
        &ts_cmd,
        env2.launchers.get(&ts_cmd).unwrap(),
        &env2.tools,
    )
    .unwrap();
    let (py_l, py_p) = materialize(
        &fs,
        home,
        state_path,
        ws_path,
        &py_cmd,
        env1.launchers.get(&py_cmd).unwrap(),
        &env1.tools,
    )
    .unwrap();
    // Changing the interpreter pin produces a distinct derived launcher tree.
    assert_ne!(ts_l1, ts_l2);

    // Verify the Python launcher points its cache prefix at `$HOME/.cache/grip-py`,
    // never inside `$GRIPSACK_HOME/store`.
    let py_dir = fs.open_dir(home.store(), &py_l.name().unwrap()).unwrap();
    let py_bytes = String::from_utf8(fs.read(&py_dir, &name("py")).unwrap()).unwrap();
    assert!(
        py_bytes.contains("'pycache_prefix='\"${HOME%/}\"'/.cache/grip-py'"),
        "{py_bytes}"
    );
    assert!(
        !py_bytes.contains("pycache_prefix=/state/store"),
        "{py_bytes}"
    );

    // Write generations 1 (rt_v1 + ts_l1 + py_l) and 2 (rt_v2 + ts_l2 + py_l), current = 2.
    let write_gen = |num: u64, rt: Sha256, ts_l: Sha256, ts_p: &Path| {
        let generation = Generation {
            format: FORMAT,
            env: None,
            mirrors: Vec::new(),
            tools: vec![
                ("python".to_owned(), Some(py_prefix)),
                ("runtime".to_owned(), Some(rt)),
                ("server".to_owned(), Some(srv_tree)),
            ],
            vars: Vec::new(),
            over: Vec::new(),
            hooks: Vec::new(),
            bin: None,
            slots: vec![
                Slot {
                    destination: "~/.local/bin/py".to_owned(),
                    mode: Mode::Link,
                    object: py_l,
                    exec: true,
                    private: false,
                    displaced: None,
                    command: true,
                    source: Some(py_p.to_string_lossy().into_owned()),
                    external_target: None,
                    keys: None,
                },
                Slot {
                    destination: "~/.local/bin/tsserver".to_owned(),
                    mode: Mode::Link,
                    object: ts_l,
                    exec: true,
                    private: false,
                    displaced: None,
                    command: true,
                    source: Some(ts_p.to_string_lossy().into_owned()),
                    external_target: None,
                    keys: None,
                },
            ],
        };
        let gens = dir(&fs, &format!("{STATE}/generations")).unwrap();
        fs.create_dir(&gens, &name(&num.to_string()), Permissions::new(0o711))
            .unwrap();
        write(
            &fs,
            &format!("{STATE}/generations/{num}/manifest"),
            &generation.encode(),
            0o600,
        );
    };
    write_gen(1, rt_v1, ts_l1, &ts_p1);
    write_gen(2, rt_v2, ts_l2, &ts_p2);
    let state_dir = dir(&fs, STATE).unwrap();
    fs.symlink(&state_dir, &name("current"), Path::new("generations/2"))
        .unwrap();

    // Publish an unreferenced garbage object to prove GC actually sweeps.
    let junk = publish(&fs, Area::Shared, "junk", b"unused");

    // Keep both generations: GC deletes `junk`, keeps BOTH launcher trees,
    // BOTH interpreter pins, the server tree, the Conda prefix, AND its package!
    let report = collect(&fs, 2).unwrap();
    assert_eq!(report.deleted.len(), 1);
    assert_eq!(report.deleted[0].object, junk);
    for kept in [
        rt_v1, rt_v2, srv_tree, py_prefix, pkg_sha, ts_l1, ts_l2, py_l,
    ] {
        assert!(
            object::present(&kept, Area::Shared, home, &fs).unwrap(),
            "GC deleted live launcher dependency {kept}"
        );
    }

    // Generation 1's launcher still references rt_v1 in `store/` after GC.
    let l1_dir = fs.open_dir(home.store(), &ts_l1.name().unwrap()).unwrap();
    let l1_script = String::from_utf8(fs.read(&l1_dir, &name("tsserver")).unwrap()).unwrap();
    assert!(l1_script.contains(&rt_v1.to_string()), "{l1_script}");

    // Drop generation 1 (keep = 1): now rt_v1 and ts_l1 are collected while
    // generation 2's launcher, rt_v2, srv_tree, py_prefix, pkg_sha, py_l stay.
    let report2 = collect(&fs, 1).unwrap();
    let deleted: Vec<Sha256> = report2.deleted.iter().map(|d| d.object).collect();
    assert!(
        deleted.contains(&rt_v1),
        "expected rt_v1 deleted: {deleted:?}"
    );
    assert!(
        deleted.contains(&ts_l1),
        "expected ts_l1 deleted: {deleted:?}"
    );
    for kept in [rt_v2, srv_tree, py_prefix, pkg_sha, ts_l2, py_l] {
        assert!(
            object::present(&kept, Area::Shared, home, &fs).unwrap(),
            "GC deleted live gen-2 dependency {kept}"
        );
    }
}

// claim: GC-14
#[test]
fn whole_link_roots_its_tree() {
    use gripsack_engine::store::directory::{Entry as WholeEntry, Kind as WholeEntryKind};
    use gripsack_engine::store::object;

    let fs = world();
    let v1 = Plan::new().whole(
        "~/.config/plugin",
        vec![WholeEntry {
            rel: "main.py".to_owned(),
            kind: WholeEntryKind::File {
                bytes: b"v1\n".to_vec(),
                executable: true,
            },
        }],
    );
    let v2 = Plan::new().whole(
        "~/.config/plugin",
        vec![WholeEntry {
            rel: "main.py".to_owned(),
            kind: WholeEntryKind::File {
                bytes: b"v2\n".to_vec(),
                executable: true,
            },
        }],
    );
    apply(&fs, &v1).unwrap();
    apply(&fs, &v2).unwrap();

    let tree_v1 = v1.planned().publish[0].digest();
    let tree_v2 = v2.planned().publish[0].digest();
    assert_ne!(tree_v1, tree_v2);

    // Keep both generations: gen 1's whole-directory tree stays pinned and rollback works offline.
    collect(&fs, 2).unwrap();
    let st = state(&fs).unwrap();
    assert!(object::present(&tree_v1, Area::Shared, st.home(), &fs).unwrap());
    assert!(object::present(&tree_v2, Area::Shared, st.home(), &fs).unwrap());
    rollback(&fs, Some(1)).unwrap();
    assert_eq!(
        gripsack_engine::deploy::current(&fs, Path::new(STATE))
            .unwrap()
            .map(|(n, _)| n),
        Some(1)
    );

    // Roll forward to gen 2, then prune to keep=1: gen 1 and tree_v1 are collected, tree_v2 stays.
    rollback(&fs, Some(2)).unwrap();
    let report = collect(&fs, 1).unwrap();
    assert!(
        report.deleted.iter().any(|d| d.object == tree_v1),
        "expected tree_v1 collected: {:?}",
        report.deleted
    );
    assert!(!object::present(&tree_v1, Area::Shared, st.home(), &fs).unwrap());
    assert!(object::present(&tree_v2, Area::Shared, st.home(), &fs).unwrap());
}

#[test]
fn a_live_proc_environ_keeps_a_superseded_view() {
    use support::env::{MANIFEST, STATE as ENV_STATE, WORKSPACE, resolved};
    let world = support::env::World::new();
    let manifest = format!("{WORKSPACE}/gripsack.toml");
    write(&world.fs, &manifest, MANIFEST.as_bytes(), 0o644);
    let both = gripsack_engine::env::sync(&resolved(Some("cpp")), &world.sync_caps()).unwrap();
    let env_hex = both.digest.to_string();

    // Remove the project manifest so the project root is forgotten; only
    // `/proc/4242/environ` keeps `envs/<env_hex>` and its store trees alive.
    remove(&world.fs, &manifest);
    let environ_bytes = format!("HOME=/home/u\0PATH={ENV_STATE}/envs/{env_hex}/bin:/usr/bin\0");
    write(
        &world.fs,
        "/proc/4242/environ",
        environ_bytes.as_bytes(),
        0o400,
    );

    let report = collect_env(&world, 0);
    assert!(
        report.environments.is_empty(),
        "live /proc/4242/environ must keep envs/{env_hex}: {report:?}"
    );
    assert!(
        report.deleted.is_empty(),
        "live /proc/4242/environ must keep store trees of envs/{env_hex}: {report:?}"
    );
    assert!(world.names("envs").contains(&env_hex));

    // Process exits -> `/proc/4242/environ` disappears -> both view and trees are collected.
    remove(&world.fs, "/proc/4242/environ");
    let report = collect_env(&world, 0);
    assert_eq!(report.environments.len(), 1);
    assert!(!report.deleted.is_empty());
    assert!(world.names("envs").is_empty());
    assert!(world.names("store").is_empty());
}

#[test]
fn dry_run_retained_summary_matches_roots_without_changing_deletion_set() {
    let fs = generations(3);
    let roots = MemLocks::new();
    let _synced = support::gc::sync(&fs, "/projects/app", None);
    let locks = MemLocks::new();

    // Direct kernel `retention::plan` over the inventory must match `preview`'s
    // deletion set identically (retained summary never alters the plan, #792).
    let state_dir = dir(&fs, STATE).unwrap();
    let dirs = gc::inventory::Dirs::open(&fs, &state_dir, Path::new(STATE)).unwrap();
    let found = gc::inventory::read(&fs, &dirs, Some(3), None, &roots).unwrap();
    let plan = gripsack_kernel::retention::plan(&found.inventory, 2);
    let expected_pruned: Vec<u64> = plan.prune.iter().map(|id| id.value()).collect();
    let expected_deleted: std::collections::BTreeSet<Sha256> =
        plan.delete.iter().map(gc::inventory::sha).collect();

    let preview = gc::preview(2, &fs, Path::new(STATE), &locks, &roots).unwrap();
    assert_eq!(preview.pruned, expected_pruned);
    let actual_deleted: std::collections::BTreeSet<Sha256> =
        preview.deleted.iter().map(|d| d.object).collect();
    assert_eq!(actual_deleted, expected_deleted);

    // Retained summary names kept generations (2 and 3, current 3) and project root.
    assert_eq!(preview.retained.generations, vec![2, 3]);
    assert_eq!(preview.retained.current, Some(3));
    assert!(preview.retained.generation_objects > 0);
    assert_eq!(preview.retained.projects.len(), 1);
    assert_eq!(
        preview.retained.projects[0].workspace,
        std::path::PathBuf::from("/projects/app")
    );
    assert_eq!(preview.retained.projects[0].environment, "default");
    assert!(preview.retained.projects[0].objects > 0);
    assert!(preview.retained.processes.is_empty());
}
