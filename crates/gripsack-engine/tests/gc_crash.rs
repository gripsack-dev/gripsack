//! Spec: docs/spec/gc.md
//!
//! `grip gc` cut at every effect, under a kill and under every power loss
//! the pending updates allow, and the image checked as the next command
//! finds it: `store/` and `private/` hold only complete objects, every live
//! digest is still there, every generation left has its manifest, and an
//! environment under `envs/` is whole or gone (`GC-5`); then the next
//! command's recovery and a second collection end where one uncut
//! collection does, and the next apply gives a number never given.

mod support;

use gripsack_engine::port::{CrashKinds, MemFs, PendingBound, explore};
use gripsack_engine::store::{Area, Sha256};
use support::deploy::*;
use support::gc::*;

fn ensure(ok: bool, what: impl FnOnce() -> String) -> Result<(), String> {
    if ok { Ok(()) } else { Err(what()) }
}

fn plan(number: u8) -> Plan {
    let content = format!("generation {number}\n");
    Plan::new()
        .link("~/.a", content.as_bytes())
        .copy("~/.b", content.as_bytes(), false)
        .copy("~/.taken", b"ours\n", false)
}

/// Three generations, the first of which took over a file of the user's;
/// an object an environment root names, one a record names, one nothing
/// names, and the root of a process that ended; a prepared environment the
/// environment root names, whose link keeps an object, and one nothing
/// names.
struct Start {
    fs: MemFs,
    live: Vec<Sha256>,
    dead: Vec<Sha256>,
    live_env: String,
    dead_env: String,
}

/// `envs/ENV` with its one link to `target`.
fn environment(fs: &MemFs, env: &str, target: &str) {
    link(fs, &format!("{STATE}/envs/{env}/bin/tool"), target);
}

/// `envs/ENV` is there with its link, or not there at all.
fn whole_or_gone(image: &MemFs, env: &str) -> Result<(), String> {
    match found(image, &format!("{STATE}/envs/{env}")) {
        Found::Nothing => Ok(()),
        Found::Dir => ensure(
            matches!(
                found(image, &format!("{STATE}/envs/{env}/bin/tool")),
                Found::Link(_)
            ),
            || format!("envs/{env} stands emptied"),
        ),
        other => Err(format!("envs/{env} is {other:?}")),
    }
}

fn start() -> Start {
    let fs = world();
    write(&fs, &home(".taken"), b"the user's\n", 0o640);
    for number in 1..=3 {
        take_over(&fs, &plan(number)).unwrap();
    }
    let rooted = publish(&fs, Area::Shared, "tool", b"rooted\n");
    let linked = publish(&fs, Area::Shared, "linked", b"linked\n");
    let live_env = Sha256::of(b"live environment").to_string();
    environment(&fs, &live_env, &format!("{STATE}/store/{linked}/linked"));
    root(
        &fs,
        "environments",
        "work",
        &format!("{rooted}\nenv {live_env}\n"),
    );
    let recorded = publish(&fs, Area::Private, ".odd", b"recorded\n");
    record(&fs, "~/.odd", recorded);
    let loose = publish(&fs, Area::Private, "loose", b"loose\n");
    let dead_env = Sha256::of(b"dead environment").to_string();
    environment(&fs, &dead_env, &format!("{STATE}/private/{loose}/loose"));
    let ended = publish(&fs, Area::Shared, "ended", b"ended\n");
    root(&fs, "processes", "9", &format!("{ended}\n"));
    // What generation 3 names, and what generations 1 and 2 alone did.
    let mut live = objects_of(&fs, 3);
    let dead: Vec<Sha256> = objects_of(&fs, 1)
        .into_iter()
        .chain(objects_of(&fs, 2))
        .filter(|digest| !live.contains(digest))
        .collect();
    assert!(!dead.is_empty() && !live.is_empty());
    live.extend([rooted, recorded, linked]);
    Start {
        fs: fs.settled(),
        live,
        dead: [loose, ended].into_iter().chain(dead).collect(),
        live_env,
        dead_env,
    }
}

/// The objects generation `number`'s manifest names that a root holds.
fn objects_of(fs: &MemFs, number: u64) -> Vec<Sha256> {
    let Found::File(bytes, _) = found(fs, &format!("{STATE}/generations/{number}/manifest")) else {
        panic!("generation {number} has no manifest");
    };
    let generation = gripsack_engine::deploy::generation::Generation::decode(&bytes).unwrap();
    let (mut entries, displaced) = gripsack_engine::gc::inventory::pins(&generation);
    entries.extend(displaced);
    entries.retain(|digest| held(fs, digest));
    entries
}

/// The generation numbers present, and the floor.
fn numbers(image: &MemFs) -> Vec<u64> {
    let mut numbers: Vec<u64> = names(image, &format!("{STATE}/generations"))
        .iter()
        .filter_map(|name| name.parse().ok())
        .collect();
    if let Found::File(bytes, _) = found(image, &format!("{STATE}/generations/high-water")) {
        numbers.extend(String::from_utf8_lossy(&bytes).trim().parse::<u64>().ok());
    }
    numbers
}

/// What a crash image must hold before anyone recovers it.
fn safe(image: &MemFs, start: &Start) -> Result<(), String> {
    whole(image)?;
    for digest in &start.live {
        ensure(held(image, digest), || format!("{digest} is gone"))?;
    }
    ensure(
        found(image, &format!("{STATE}/envs/{}", start.live_env)) == Found::Dir,
        || "the live environment is gone".into(),
    )?;
    whole_or_gone(image, &start.live_env)?;
    whole_or_gone(image, &start.dead_env)?;
    ensure(kept_user(image), || "the user's file is lost".into())
}

fn kept_user(image: &MemFs) -> bool {
    kept(image, b"the user's\n")
}

/// The next `grip gc` finishes what was cut: the generations and objects
/// are those of an uncut collection, nothing is left in `staging/`, and
/// the next apply's number is one never given.
fn finished(image: &MemFs, start: &Start) -> Result<(), String> {
    collect(image, 1).map_err(|error| format!("the next collection: {error}"))?;
    let generations = names(image, &format!("{STATE}/generations"));
    ensure(generations == ["3", "high-water"], || {
        format!("generations: {generations:?}")
    })?;
    ensure(names(image, &format!("{STATE}/staging")).is_empty(), || {
        format!("staging: {:?}", names(image, &format!("{STATE}/staging")))
    })?;
    for digest in &start.dead {
        ensure(!held(image, digest), || format!("{digest} is still there"))?;
    }
    ensure(
        found(image, &format!("{STATE}/envs/{}", start.dead_env)) == Found::Nothing,
        || "the dead environment is still there".into(),
    )?;
    safe(image, start)?;
    take_over(image, &plan(4)).map_err(|error| format!("the next apply: {error}"))?;
    let generations = names(image, &format!("{STATE}/generations"));
    ensure(generations.contains(&"4".to_owned()), || {
        format!("the next apply gave {generations:?}")
    })
}

// claim: GC-5
#[test]
fn every_cut() {
    let start = start();
    let explored = explore(
        &start.fs,
        CrashKinds::Kill,
        PendingBound::default(),
        |fs| collect(fs, 1).map(|_| ()).map_err(|error| gc_io(fs, error)),
        |image, _| {
            safe(&image, &start)?;
            finished(&image, &start)
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.cuts > 10, "{explored:?}");
}

/// Two generations with no entry, small enough that every subset of the
/// pending updates is tried; rolled back to the first, so `keep` 0 prunes
/// the newest and only the floor keeps its number. With `loose`, one
/// object nothing names.
fn rolled_back(loose: bool) -> (MemFs, Option<Sha256>) {
    let fs = world();
    take_over(&fs, &Plan::new().env("a")).unwrap();
    take_over(&fs, &Plan::new().env("b")).unwrap();
    rollback(&fs, Some(1)).unwrap();
    let loose = loose.then(|| publish(&fs, Area::Private, "loose", b"loose\n"));
    (fs.settled(), loose)
}

/// One generation and two objects nothing names, spanning a partial batch.
fn loose_objects() -> (MemFs, [Sha256; 2]) {
    let fs = world();
    take_over(&fs, &Plan::new().env("a")).unwrap();
    let loose = publish(&fs, Area::Private, "loose", b"loose\n");
    let other = publish(&fs, Area::Shared, "other", b"other\n");
    (fs.settled(), [loose, other])
}

/// What every power-loss image must give: whole objects and generations,
/// generation 1 with its manifest, and a number at least `given` on record.
fn durable(image: &MemFs, given: u64) -> Result<(), String> {
    whole(image)?;
    ensure(
        matches!(
            found(image, &format!("{STATE}/generations/1/manifest")),
            Found::File(..)
        ),
        || "generation 1 is gone".into(),
    )?;
    let most = numbers(image).into_iter().max().unwrap_or(0);
    ensure(most >= given, || {
        format!("{given} can be given again: {:?}", numbers(image))
    })
}

/// Under power loss a rename into `staging/` can leave both names: the
/// recovery sweep must not empty the generation that still stands under
/// its own name, and the floor is durable before the newest generation
/// goes.
// claim: GC-5
#[test]
fn every_power_loss() {
    let (initial, _) = rolled_back(false);
    let explored = explore(
        &initial,
        CrashKinds::PowerLoss,
        PendingBound(14),
        |fs| collect(fs, 0).map(|_| ()).map_err(|error| gc_io(fs, error)),
        |image, _| {
            durable(&image, 2)?;
            collect(&image, 0).map_err(|error| format!("the next collection: {error}"))?;
            durable(&image, 2)?;
            let generations = names(&image, &format!("{STATE}/generations"));
            ensure(generations == ["1", "high-water"], || {
                format!("{generations:?}")
            })?;
            ensure(
                names(&image, &format!("{STATE}/staging")).is_empty(),
                || "staging".into(),
            )
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.images > explored.cuts, "{explored:?}");
}

/// The same for an object: under either of its names it is whole, and the
/// next collection removes it.
// claim: GC-5
#[test]
fn every_power_loss_of_an_object() {
    let (initial, loose) = loose_objects();
    let partial = std::cell::Cell::new(false);
    let explored = explore(
        &initial,
        CrashKinds::PowerLoss,
        PendingBound(14),
        |fs| collect(fs, 0).map(|_| ()).map_err(|error| gc_io(fs, error)),
        |image, _| {
            durable(&image, 1)?;
            if loose.iter().filter(|object| held(&image, object)).count() == 1 {
                partial.set(true);
            }
            collect(&image, 0).map_err(|error| format!("the next collection: {error}"))?;
            durable(&image, 1)?;
            ensure(!loose.iter().any(|object| held(&image, object)), || {
                "a loose object is still there".into()
            })?;
            ensure(
                names(&image, &format!("{STATE}/staging")).is_empty(),
                || "staging".into(),
            )
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.images > explored.cuts, "{explored:?}");
    assert!(partial.get(), "no crash image between the two moves");
}

/// `apply`'s pruning, killed or powered off anywhere: generations stay
/// whole, no object goes, and no number can be given twice.
#[test]
fn apply_prune_every_cut() {
    let (initial, loose) = rolled_back(true);
    let loose = loose.unwrap();
    let explored = explore(
        &initial,
        CrashKinds::Both,
        PendingBound(14),
        |fs| {
            let state = state(fs)?;
            let (held, _) = recovered(fs).map_err(|error| io(fs, error))?;
            gripsack_engine::gc::prune(&held, 0, fs, &state)
                .map(|_| ())
                .map_err(|error| gc_io(fs, error))
        },
        |image, _| {
            durable(&image, 2)?;
            ensure(held(&image, &loose), || "apply deleted an object".into())?;
            recovered(&image).map_err(|error| format!("recovery: {error}"))?;
            durable(&image, 2)?;
            // What a power loss left under two names stays, as a generation
            // or an object; the next `gc` finishes the prune.
            collect(&image, 0).map_err(|error| format!("the next collection: {error}"))?;
            durable(&image, 2)?;
            let generations = names(&image, &format!("{STATE}/generations"));
            ensure(generations == ["1", "high-water"], || {
                format!("{generations:?}")
            })?;
            ensure(
                names(&image, &format!("{STATE}/staging")).is_empty(),
                || "staging".into(),
            )
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.cuts > 5, "{explored:?}");
}

/// One generation and one environment nothing names.
fn loose_environment() -> (MemFs, String) {
    let fs = world();
    take_over(&fs, &Plan::new().env("a")).unwrap();
    let env = Sha256::of(b"loose environment").to_string();
    environment(&fs, &env, "/nowhere/tool");
    (fs.settled(), env)
}

/// The same for an environment of `envs/`: a power loss can leave it under
/// its own name and under `staging/`. The next command's recovery must not
/// empty it there, or a later `sync` would take an empty directory for a
/// prepared environment; the next collection removes it.
// claim: GC-5
#[test]
fn every_power_loss_of_an_environment() {
    let (initial, env) = loose_environment();
    let explored = explore(
        &initial,
        CrashKinds::PowerLoss,
        PendingBound(14),
        |fs| collect(fs, 0).map(|_| ()).map_err(|error| gc_io(fs, error)),
        |image, _| {
            durable(&image, 1)?;
            whole_or_gone(&image, &env)?;
            recovered(&image).map_err(|error| format!("recovery: {error}"))?;
            whole_or_gone(&image, &env)?;
            collect(&image, 0).map_err(|error| format!("the next collection: {error}"))?;
            ensure(
                found(&image, &format!("{STATE}/envs/{env}")) == Found::Nothing,
                || "the environment is still there".into(),
            )?;
            ensure(
                names(&image, &format!("{STATE}/staging")).is_empty(),
                || "staging".into(),
            )
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.images > explored.cuts, "{explored:?}");
}

// claim: DEP-54
#[test]
fn whole_link_displaced_archive_survives_gc() {
    use gripsack_engine::store::directory::{Entry as WholeEntry, Kind as WholeEntryKind};

    let fs = world();
    write(&fs, &home(".config/plugin/user.txt"), b"mine\n", 0o600);
    let plan = Plan::new().whole(
        "~/.config/plugin",
        vec![WholeEntry {
            rel: "main.py".to_owned(),
            kind: WholeEntryKind::File {
                bytes: b"print('v1')\n".to_vec(),
                executable: true,
            },
        }],
    );
    take_over(&fs, &plan).unwrap();
    // Apply gen 2 (empty) so gen 1 is pruned by gc(keep=1); the displaced
    // directory archive in `roots/displaced/` and visible aside must survive!
    apply(&fs, &Plan::new()).unwrap();
    let initial = fs.settled();
    let aside_names: Vec<String> = names(&initial, &home(".config"))
        .into_iter()
        .filter(|entry| {
            found(&initial, &home(&format!(".config/{entry}/user.txt")))
                == Found::File(b"mine\n".to_vec(), 0o600)
        })
        .collect();
    assert!(!aside_names.is_empty(), "expected visible aside directory");
    let displaced_before = names(&initial, &format!("{STATE}/roots/displaced"));
    assert!(!displaced_before.is_empty(), "expected displaced record");

    let explored = explore(
        &initial,
        CrashKinds::Kill,
        PendingBound::default(),
        |fs| collect(fs, 1).map(|_| ()).map_err(|error| gc_io(fs, error)),
        |image, _| {
            collect(&image, 1).map_err(|error| format!("gc recovery: {error}"))?;
            ensure(
                names(&image, &format!("{STATE}/roots/displaced")) == displaced_before,
                || "gc removed displaced record".into(),
            )?;
            ensure(
                aside_names.iter().all(|entry| {
                    found(&image, &home(&format!(".config/{entry}/user.txt")))
                        == Found::File(b"mine\n".to_vec(), 0o600)
                }),
                || "gc touched visible aside directory".into(),
            )?;
            Ok(())
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.cuts > 3, "{explored:?}");
}
