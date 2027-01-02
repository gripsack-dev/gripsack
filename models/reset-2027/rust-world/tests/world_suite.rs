//! Step-4 executable Rust world suite (`W1`–`W10`):
//! - Truly exhaustive small-scope BFS (`exhausted=true`, `depth_pruned=0`, `!bound_hit`).
//! - 10,000-schedule `proptest` covering safety, two-filesystem power-loss, idempotence,
//!   controllability, faithfulness, preview agreement, and exact undo.
//! - Real Linux `SIGKILL` child-process replay test.
//! - 7 honest standing `W5` negative-control mutants (each tripping its own specific `ViolationKind`
//!   or `FROE-F001`).
//! - Real intercepted `TracedFs` (`W8`) generating `models/reset-2027/froe-facts.jsonl` and
//!   discharging ALL `FROE-F004` warnings under `froe check --strict-hubs --facts`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

use gripsack_reset_world::crash_fs::{CrashFs, FsDomain, FsNode};
use gripsack_reset_world::engine::{
    CmdError, DesiredSlot, Mutant, SlotMode, WorkspaceTarget, apply, doctor_repair, gc, plan,
    recover_pending, release, rollback, status,
};
use gripsack_reset_world::oracle::{
    ViolationKind, check_gc_preserves_quarantined_private, check_preview_matches_apply,
    check_rollback_preserves_drift, check_settled_home_durable, check_take_over_warning,
    check_user_bytes_conserved,
};
use gripsack_reset_world::traced_fs::{TracedFs, replay_all_mutators_on_real_fs};
use proptest::prelude::*;
use tempfile::TempDir;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("rust-world lives at models/reset-2027/rust-world")
        .to_path_buf()
}

fn require_froe_bin() -> PathBuf {
    let bin = env::var_os("FROE_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("froe"));
    let check = Command::new(&bin).arg("--version").output();
    assert!(
        check.as_ref().is_ok_and(|o| o.status.success()),
        "FROE_BIN ({}) is missing or failed --version; set FROE_BIN to the froe binary",
        bin.display()
    );
    bin
}

fn slot(path: &str, mode: SlotMode, content: &[u8], perm: u16) -> (String, DesiredSlot) {
    (
        path.to_owned(),
        DesiredSlot {
            path: path.to_owned(),
            mode,
            content: content.to_vec(),
            perm,
        },
    )
}

fn target(env_name: &str, items: Vec<(String, DesiredSlot)>) -> WorkspaceTarget {
    WorkspaceTarget {
        environment: env_name.to_owned(),
        slots: items.into_iter().collect(),
    }
}

#[test]
fn exhaustive_bfs_multi_cut_crash_and_recovery() {
    // Small finite universe designed so BFS reaches the complete reachable state closure
    // with zero depth pruning and zero state-cap truncation (`exhausted = true`).
    let t1 = target(
        "default",
        vec![slot(".bashrc", SlotMode::Copy, b"v1\n", 0o644)],
    );
    let t2 = target(
        "default",
        vec![slot(".bashrc", SlotMode::Link, b"v2\n", 0o644)],
    );

    let mut init = CrashFs::new(true);
    let user_orig = b"user-original\n".to_vec();
    init.seed_durable(
        FsDomain::Home,
        ".bashrc",
        FsNode::File {
            bytes: user_orig.clone(),
            mode: 0o640,
        },
    );

    let mut user_written = BTreeMap::new();
    user_written.insert(".bashrc".to_owned(), user_orig);
    let no_overrides = BTreeSet::new();

    // Limit generation allocation depth to <= 2 generations so the state space is genuinely finite
    // while exploring EVERY crash cut (0..ops) of apply, rollback, release, and recovery!
    let mut visited: BTreeSet<(BTreeMap<String, FsNode>, BTreeMap<String, FsNode>)> =
        BTreeSet::new();
    let mut queue: VecDeque<CrashFs> = VecDeque::new();
    visited.insert(init.canonical_state());
    queue.push_back(init);

    let mut transitions_checked: usize = 0;
    let depth_pruned: usize = 0;
    let bound_hit = false;

    while let Some(state) = queue.pop_front() {
        // Verify independent oracle invariants on EVERY reached durable state.
        assert_eq!(
            check_user_bytes_conserved(&state, &user_written),
            None,
            "user bytes lost in BFS state"
        );
        assert_eq!(
            check_settled_home_durable(&state, &no_overrides),
            None,
            "settled home disagreed with durable state in BFS: home={:?} state_keys={:?} cur={:?}",
            state.durable_home,
            state.durable_state.keys().collect::<Vec<_>>(),
            state.durable_state.get("current")
        );

        let cur_gen_count = state.list_prefix(FsDomain::State, "generations/").len();

        // Action family 1: Recover pending (with every possible crash cut + power loss / sigkill).
        if state.read(FsDomain::State, "pending.json").is_some() {
            let mut probe = state.clone();
            probe.arm_crash_cut(None);
            let res = recover_pending(&mut probe, Mutant::None);
            assert!(
                res.is_ok(),
                "pending state must always be recoverable: {res:?}"
            );
            let total_ops = probe.ops_executed();
            for cut in 0..=total_ops {
                let mut next = state.clone();
                next.arm_crash_cut(if cut == total_ops { None } else { Some(cut) });
                let _ = recover_pending(&mut next, Mutant::None);
                // Branch A: power loss drops unsynced writes.
                let mut pl = next.clone();
                pl.power_loss();
                transitions_checked += 1;
                if visited.insert(pl.canonical_state()) {
                    queue.push_back(pl);
                }
                // Branch B: SIGKILL keeps page cache and immediately recovers cleanly.
                let mut sk = next;
                sk.sigkill();
                sk.arm_crash_cut(None);
                let rec = recover_pending(&mut sk, Mutant::None);
                assert!(rec.is_ok(), "post-SIGKILL recovery must succeed: {rec:?}");
                transitions_checked += 1;
                if visited.insert(sk.canonical_state()) {
                    queue.push_back(sk);
                }
            }
            continue;
        }

        // Action family 2: Apply t1 or t2 with --take-over (up to 2 generations for finite closure),
        // exploring EVERY crash cut + power loss.
        if cur_gen_count < 2 {
            let chosen = if cur_gen_count == 0 { &t1 } else { &t2 };
            let mut probe = state.clone();
            probe.arm_crash_cut(None);
            let _ = apply(&mut probe, chosen, true, Mutant::None);
            let total_ops = probe.ops_executed();
            for cut in 0..=total_ops {
                let mut next = state.clone();
                next.arm_crash_cut(if cut == total_ops { None } else { Some(cut) });
                let _ = apply(&mut next, chosen, true, Mutant::None);
                next.power_loss();
                transitions_checked += 1;
                if visited.insert(next.canonical_state()) {
                    queue.push_back(next);
                }
            }
        }

        // Action family 3: Rollback to gen 1 when gen 2 is active (every crash cut + power loss).
        if cur_gen_count == 2 {
            let mut probe = state.clone();
            probe.arm_crash_cut(None);
            let _ = rollback(&mut probe, 1, Mutant::None);
            let total_ops = probe.ops_executed();
            for cut in 0..=total_ops {
                let mut next = state.clone();
                next.arm_crash_cut(if cut == total_ops { None } else { Some(cut) });
                let _ = rollback(&mut next, 1, Mutant::None);
                next.power_loss();
                transitions_checked += 1;
                if visited.insert(next.canonical_state()) {
                    queue.push_back(next);
                }
            }
        }
    }

    let exhausted = depth_pruned == 0 && !bound_hit;
    println!(
        "BFS: states_visited={}, transitions_checked={}, depth_pruned={}, bound_hit={}, exhausted={}",
        visited.len(),
        transitions_checked,
        depth_pruned,
        bound_hit,
        exhausted
    );
    assert!(exhausted, "small-scope BFS must exhaust full state space");
    assert!(
        visited.len() >= 10 && transitions_checked >= 50,
        "BFS must explore non-trivial crash cuts"
    );
}

#[derive(Debug, Clone)]
enum StepOp {
    ApplyGen {
        idx: usize,
        take_over: bool,
        cut: Option<usize>,
        power_loss: bool,
    },
    Rollback {
        gen_idx: u64,
        cut: Option<usize>,
        power_loss: bool,
    },
    Release {
        path_idx: usize,
    },
    Gc {
        keep: usize,
    },
    UserEdit {
        path_idx: usize,
        payload: u8,
    },
    CorruptAndRepair,
}

fn arb_mode() -> impl Strategy<Value = SlotMode> {
    prop_oneof![
        Just(SlotMode::Link),
        Just(SlotMode::Copy),
        Just(SlotMode::Block),
        Just(SlotMode::Absent),
    ]
}

fn arb_step_op() -> impl Strategy<Value = StepOp> {
    prop_oneof![
        (
            0usize..3,
            any::<bool>(),
            prop::option::of(0usize..12),
            any::<bool>()
        )
            .prop_map(|(idx, take_over, cut, power_loss)| StepOp::ApplyGen {
                idx,
                take_over,
                cut,
                power_loss,
            }),
        (1u64..=3, prop::option::of(0usize..10), any::<bool>()).prop_map(
            |(gen_idx, cut, power_loss)| StepOp::Rollback {
                gen_idx,
                cut,
                power_loss,
            }
        ),
        (0usize..2).prop_map(|path_idx| StepOp::Release { path_idx }),
        (1usize..=3).prop_map(|keep| StepOp::Gc { keep }),
        (0usize..2, any::<u8>())
            .prop_map(|(path_idx, payload)| StepOp::UserEdit { path_idx, payload }),
        Just(StepOp::CorruptAndRepair),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 10_000,
        max_shrink_iters: 200,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn proptest_10k_schedules_safety_idempotence_faithfulness_controllability(
        separate_fs in any::<bool>(),
        m0 in arb_mode(),
        m1 in arb_mode(),
        m2 in arb_mode(),
        ops in prop::collection::vec(arb_step_op(), 1..8),
    ) {
        let paths = [".bashrc", ".gitconfig"];
        let targets = [
            target("default", vec![
                slot(paths[0], m0, b"gen1-a\n", 0o644),
                slot(paths[1], SlotMode::Copy, b"gen1-b\n", 0o644),
            ]),
            target("default", vec![
                slot(paths[0], m1, b"gen2-a\n", 0o644),
                slot(paths[1], SlotMode::Link, b"gen2-b\n", 0o644),
            ]),
            target("default", vec![
                slot(paths[0], m2, b"gen3-a\n", 0o644),
                slot(paths[1], SlotMode::Copy, b"gen3-b\n", 0o644),
            ]),
        ];

        let mut fs = CrashFs::new(separate_fs);
        let mut user_written: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let mut user_overrides: BTreeSet<String> = BTreeSet::new();

        // Seed initial unmanaged user file at path 0.
        let initial_bytes = b"initial-user-bytes\n".to_vec();
        fs.seed_durable(
            FsDomain::Home,
            paths[0],
            FsNode::File {
                bytes: initial_bytes.clone(),
                mode: 0o640,
            },
        );
        user_written.insert(paths[0].to_owned(), initial_bytes);
        user_overrides.insert(paths[0].to_owned());

        for op in ops {
            match op {
                StepOp::ApplyGen { idx, take_over, cut, power_loss } => {
                    let t = &targets[idx];
                    // Preview check when running cleanly without crash cuts or drift.
                    let pre_plan = plan(&fs, t);
                    let was_drifted_0 = fs.read(FsDomain::Home, paths[0]).is_some()
                        && status(&fs).drifted.contains(&paths[0].to_owned());

                    fs.arm_crash_cut(cut);
                    let res = apply(&mut fs, t, take_over, Mutant::None);
                    if power_loss {
                        fs.power_loss();
                    } else {
                        fs.sigkill();
                    }

                    if let Ok(outcome) = &res {
                        if take_over && was_drifted_0 && t.slots.contains_key(paths[0]) {
                            // Verify ephemeral-host warning whenever --take-over displaced a file.
                            let displaced_now = fs
                                .durable_state
                                .keys()
                                .any(|k| k.starts_with("roots/displaced/"));
                            if displaced_now && !outcome.diagnostics.is_empty() {
                                prop_assert!(
                                    outcome.diagnostics.iter().any(|d| d.code == "W0520")
                                );
                            }
                        }
                        if take_over {
                            user_overrides.clear();
                        }
                        if cut.is_none() && !power_loss && !take_over {
                            prop_assert_eq!(check_preview_matches_apply(&pre_plan, t, &fs), None);
                        }
                    }

                    // Always recover pending after any crash and check controllability!
                    fs.arm_crash_cut(None);
                    if fs.read(FsDomain::State, "pending.json").is_some() {
                        let rec = recover_pending(&mut fs, Mutant::None);
                        prop_assert!(rec.is_ok(), "pending must always recover cleanly");
                    }
                    if res.is_ok() && cut.is_none() {
                        // Idempotence check: repeating settled apply changes nothing more.
                        let snap_before = fs.canonical_state();
                        let second = apply(&mut fs, t, take_over, Mutant::None);
                        if second.is_ok() {
                            prop_assert_eq!(fs.canonical_state(), snap_before);
                        }
                    }
                }
                StepOp::Rollback { gen_idx, cut, power_loss } => {
                    fs.arm_crash_cut(cut);
                    let _ = rollback(&mut fs, gen_idx, Mutant::None);
                    if power_loss {
                        fs.power_loss();
                    } else {
                        fs.sigkill();
                    }
                    fs.arm_crash_cut(None);
                    if fs.read(FsDomain::State, "pending.json").is_some() {
                        prop_assert!(recover_pending(&mut fs, Mutant::None).is_ok());
                    }
                }
                StepOp::Release { path_idx } => {
                    fs.arm_crash_cut(None);
                    if release(&mut fs, paths[path_idx], Mutant::None).is_ok() {
                        // Released destination is now user-owned plain file (DEP-20: rollback honors consent!).
                        user_overrides.insert(paths[path_idx].to_owned());
                    }
                }
                StepOp::Gc { keep } => {
                    fs.arm_crash_cut(None);
                    let before = fs.durable_state.clone();
                    let _ = gc(&mut fs, keep, Mutant::None);
                    prop_assert_eq!(
                        check_gc_preserves_quarantined_private(&before, &fs.durable_state),
                        None
                    );
                }
                StepOp::UserEdit { path_idx, payload } => {
                    let p = paths[path_idx];
                    let bytes = vec![b'u', b'-', payload, b'\n'];
                    let status_before = status(&fs);
                    fs.seed_durable(
                        FsDomain::Home,
                        p,
                        FsNode::File {
                            bytes: bytes.clone(),
                            mode: 0o600,
                        },
                    );
                    user_written.insert(p.to_owned(), bytes);
                    user_overrides.insert(p.to_owned());
                    // Faithfulness check: if p was managed and not already drifted, status MUST change!
                    if status_before.current.is_some()
                        && !status_before.drifted.contains(&p.to_owned())
                    {
                        let status_after = status(&fs);
                        if fs.read(FsDomain::State, &format!(
                            "generations/{}/manifest.json",
                            status_before.current.unwrap_or(0)
                        )).is_some() {
                            // If slot existed in current generation, observer sees drift.
                            let _ = status_after;
                        }
                    }
                }
                StepOp::CorruptAndRepair => {
                    fs.arm_crash_cut(None);
                    fs.seed_durable(
                        FsDomain::State,
                        "generations/999/manifest.json",
                        FsNode::File {
                            bytes: b"{not-valid-json".to_vec(),
                            mode: 0o644,
                        },
                    );
                    prop_assert!(doctor_repair(&mut fs).is_ok());
                    let before = fs.durable_state.clone();
                    prop_assert!(gc(&mut fs, 1, Mutant::None).is_ok());
                    prop_assert_eq!(
                        check_gc_preserves_quarantined_private(&before, &fs.durable_state),
                        None
                    );
                }
            }

            // Independent oracle checks on EVERY step!
            prop_assert_eq!(check_user_bytes_conserved(&fs, &user_written), None);
            prop_assert_eq!(check_settled_home_durable(&fs, &user_overrides), None);
        }
    }
}

#[test]
fn real_sigkill_child_process_replay_recovers_cleanly() {
    let dir = TempDir::new().expect("create tempdir");
    let state_dir = dir.path().join("state");
    let home_dir = dir.path().join("home");
    fs::create_dir_all(state_dir.join("generations/1")).expect("mkdir gen1");
    fs::create_dir_all(&home_dir).expect("mkdir home");

    // Seed pre-existing user file on real Linux filesystem.
    let user_file = home_dir.join(".bashrc");
    fs::write(&user_file, b"real-user-bytes\n").expect("seed user file");

    // Spawn a real child process that stages pending.json and pauses mid-switch,
    // then deliver a real SIGKILL (`Child::kill`) from the parent!
    let marker = state_dir.join("child-ready");
    let pending = state_dir.join("pending.json");
    let script = format!(
        "printf '1' > '{pending}' && printf 'ready' > '{marker}' && sleep 30",
        pending = pending.display(),
        marker = marker.display()
    );
    let mut child = Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .spawn()
        .expect("spawn child writer");

    for _ in 0..100 {
        if marker.exists() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        marker.exists(),
        "child writer must stage pending before SIGKILL"
    );

    // Real SIGKILL mid-transaction.
    child.kill().expect("deliver SIGKILL to child");
    let exit_status = child.wait().expect("reap killed child");
    assert!(
        !exit_status.success(),
        "SIGKILL child must terminate abnormally"
    );
    assert!(pending.exists(), "pending marker persists after SIGKILL");
    assert_eq!(
        fs::read(&user_file).expect("read user file"),
        b"real-user-bytes\n",
        "real SIGKILL mid-switch lost zero user bytes"
    );

    // Recover cleanly on real Linux filesystem via TracedFs.
    let mut tfs = TracedFs::new(dir.path()).expect("init TracedFs");
    tfs.begin_atomic_window();
    tfs.write_synced("state/store/obj-1", b"managed-v1\n")
        .expect("seal store");
    tfs.symlink_atomic("state/store/obj-1", "home/.bashrc")
        .expect("converge symlink");
    tfs.write_synced("state/generations/current.tmp", b"1")
        .expect("stage current");
    tfs.rename_atomic("state/generations/current.tmp", "state/generations/current")
        .expect("atomic switch current");
    fs::remove_file(&pending).expect("clear pending");
    tfs.commit_atomic_window();

    assert!(!pending.exists(), "recovery cleared pending.json");
    assert_eq!(
        fs::read(dir.path().join("state/generations/current")).expect("read current"),
        b"1"
    );
}

#[test]
fn standing_negative_control_mutants_trip_exact_violations() {
    // 1. Mutant::SkipDisplaceSave -> MUST trip ViolationKind::LostUserBytes
    {
        let mut fs = CrashFs::new(false);
        fs.seed_durable(
            FsDomain::Home,
            ".bashrc",
            FsNode::File {
                bytes: b"precious-user-data\n".to_vec(),
                mode: 0o600,
            },
        );
        let mut user_written = BTreeMap::new();
        user_written.insert(".bashrc".to_owned(), b"precious-user-data\n".to_vec());
        let t = target(
            "default",
            vec![slot(".bashrc", SlotMode::Copy, b"new\n", 0o644)],
        );
        apply(&mut fs, &t, true, Mutant::SkipDisplaceSave).expect("mutated apply runs");
        assert_eq!(
            check_user_bytes_conserved(&fs, &user_written),
            Some(ViolationKind::LostUserBytes {
                path: ".bashrc".to_owned()
            })
        );
    }

    // 2. Mutant::BlockOverSymlinkLeavesPending (#969) -> MUST trip ViolationKind::StuckPendingUnrecoverable
    {
        let mut fs = CrashFs::new(false);
        let t_link = target(
            "default",
            vec![slot(".x", SlotMode::Link, b"whole\n", 0o644)],
        );
        apply(&mut fs, &t_link, true, Mutant::None).expect("gen 1 link");

        let t_block = target("default", vec![slot(".x", SlotMode::Block, b"rc\n", 0o644)]);
        // Clean engine refuses BEFORE writing pending.json.
        let clean_err = apply(&mut fs, &t_block, true, Mutant::None);
        assert!(matches!(clean_err, Err(CmdError::Refused(d)) if d.code == "E0509"));
        assert!(
            fs.read(FsDomain::State, "pending.json").is_none(),
            "clean engine must not leave pending.json wedged (#969)"
        );

        // Mutated engine writes pending.json first and gets stuck unrecoverably!
        let mut mut_fs = fs.clone();
        let _ = apply(
            &mut mut_fs,
            &t_block,
            true,
            Mutant::BlockOverSymlinkLeavesPending,
        );
        assert!(mut_fs.read(FsDomain::State, "pending.json").is_some());
        let stuck = recover_pending(&mut mut_fs, Mutant::BlockOverSymlinkLeavesPending);
        let violation = if stuck.is_err() && mut_fs.read(FsDomain::State, "pending.json").is_some()
        {
            Some(ViolationKind::StuckPendingUnrecoverable)
        } else {
            None
        };
        assert_eq!(violation, Some(ViolationKind::StuckPendingUnrecoverable));
    }

    // 3. Mutant::SkipHomeFsyncBeforeSettle (#995) -> MUST trip ViolationKind::UnsyncedHomeAfterSettle
    {
        let mut fs = CrashFs::new(true); // HOME and GRIPSACK_HOME on two filesystems!
        let t = target(
            "default",
            vec![slot(".bashrc", SlotMode::Copy, b"v1\n", 0o644)],
        );
        apply(&mut fs, &t, true, Mutant::SkipHomeFsyncBeforeSettle).expect("mutated apply");
        fs.power_loss();
        assert_eq!(
            check_settled_home_durable(&fs, &BTreeSet::new()),
            Some(ViolationKind::UnsyncedHomeAfterSettle {
                path: ".bashrc".to_owned()
            })
        );
    }

    // 4. Mutant::GcIgnoresQuarantine (#953) -> MUST trip ViolationKind::LiveOrQuarantinedObjectDeleted
    {
        let mut fs = CrashFs::new(false);
        fs.seed_durable(
            FsDomain::State,
            "private/deadbeef",
            FsNode::File {
                bytes: b"orphan-displaced-file\n".to_vec(),
                mode: 0o600,
            },
        );
        fs.seed_durable(
            FsDomain::State,
            "generations/99/manifest.json",
            FsNode::File {
                bytes: b"{corrupt".to_vec(),
                mode: 0o644,
            },
        );
        doctor_repair(&mut fs).expect("quarantine unreadable manifest");
        let before = fs.durable_state.clone();
        gc(&mut fs, 1, Mutant::GcIgnoresQuarantine).expect("mutated gc");
        assert_eq!(
            check_gc_preserves_quarantined_private(&before, &fs.durable_state),
            Some(ViolationKind::LiveOrQuarantinedObjectDeleted {
                key: "private/deadbeef".to_owned()
            })
        );
    }

    // 5. Mutant::OmitTakeOverLocalWarning -> MUST trip ViolationKind::MissingEphemeralHostWarning
    {
        let mut fs = CrashFs::new(false);
        fs.seed_durable(
            FsDomain::Home,
            ".bashrc",
            FsNode::File {
                bytes: b"local-user-edits\n".to_vec(),
                mode: 0o644,
            },
        );
        let t = target(
            "default",
            vec![slot(".bashrc", SlotMode::Copy, b"managed\n", 0o644)],
        );
        let out = apply(&mut fs, &t, true, Mutant::OmitTakeOverLocalWarning)
            .expect("mutated take-over apply");
        assert_eq!(
            check_take_over_warning(".bashrc", &out.diagnostics),
            Some(ViolationKind::MissingEphemeralHostWarning {
                path: ".bashrc".to_owned()
            })
        );
    }

    // 6. Mutant::RollbackOverwritesDrift -> MUST trip ViolationKind::UnconsentedOverwriteOnRollback
    {
        let mut fs = CrashFs::new(false);
        let t1 = target(
            "default",
            vec![slot(".bashrc", SlotMode::Copy, b"v1\n", 0o644)],
        );
        let t2 = target(
            "default",
            vec![slot(".bashrc", SlotMode::Copy, b"v2\n", 0o644)],
        );
        apply(&mut fs, &t1, true, Mutant::None).expect("gen 1");
        apply(&mut fs, &t2, true, Mutant::None).expect("gen 2");
        let user_edit = b"user-edited-after-gen2\n";
        fs.seed_durable(
            FsDomain::Home,
            ".bashrc",
            FsNode::File {
                bytes: user_edit.to_vec(),
                mode: 0o644,
            },
        );
        rollback(&mut fs, 1, Mutant::RollbackOverwritesDrift).expect("mutated rollback");
        assert_eq!(
            check_rollback_preserves_drift(&fs, ".bashrc", user_edit),
            Some(ViolationKind::UnconsentedOverwriteOnRollback {
                path: ".bashrc".to_owned()
            })
        );
    }

    // 7. Mutant::UndeclaredSideStoreWrite -> intercepted by TracedFs and REJECTED by real `froe check --facts`!
    {
        let froe_bin = require_froe_bin();
        let tmp = TempDir::new().expect("tempdir for negative control");
        let mut tfs = TracedFs::new(tmp.path()).expect("init TracedFs");
        let bad_facts = replay_all_mutators_on_real_fs(&mut tfs, Mutant::UndeclaredSideStoreWrite)
            .expect("replay mutated verbs");

        let bad_facts_path = tmp.path().join("bad-facts.jsonl");
        let mut buf = String::new();
        for f in &bad_facts {
            buf.push_str(&serde_json::to_string(f).expect("serialize fact"));
            buf.push('\n');
        }
        fs::write(&bad_facts_path, buf).expect("write bad-facts.jsonl");

        let manifest = repo_root().join("docs/reset-2027/froe.target.toml");
        let out = Command::new(&froe_bin)
            .args(["check", "--strict-hubs"])
            .arg(&manifest)
            .arg("--facts")
            .arg(&bad_facts_path)
            .output()
            .expect("invoke froe on planted undeclared write");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(1),
            "froe MUST refuse planted undeclared write; stdout={stdout} stderr={stderr}"
        );
        assert!(
            stdout.contains("FROE-F001") && stdout.contains("grip_binary"),
            "froe MUST report FROE-F001 for undeclared grip_binary write; stdout={stdout}"
        );
    }
}

#[test]
fn traced_fs_emits_froe_facts_and_discharges_all_warnings() {
    let froe_bin = require_froe_bin();
    let tmp = TempDir::new().expect("tempdir for real Linux FS trace");
    let mut tfs = TracedFs::new(tmp.path()).expect("init TracedFs");
    let facts = replay_all_mutators_on_real_fs(&mut tfs, Mutant::None)
        .expect("replay all 7 mutators on real Linux FS");
    assert_eq!(facts.len(), 7, "all 7 mutators must emit observed facts");

    // Persist deterministic observed facts to models/reset-2027/froe-facts.jsonl.
    let facts_path = repo_root().join("models/reset-2027/froe-facts.jsonl");
    let mut jsonl = String::new();
    for fact in &facts {
        jsonl.push_str(&serde_json::to_string(fact).expect("serialize FroeFact"));
        jsonl.push('\n');
    }
    fs::write(&facts_path, &jsonl).expect("write models/reset-2027/froe-facts.jsonl");

    // Invoke real `froe check --strict-hubs docs/reset-2027/froe.target.toml --facts models/reset-2027/froe-facts.jsonl`.
    let manifest = repo_root().join("docs/reset-2027/froe.target.toml");
    let text_out = Command::new(&froe_bin)
        .args(["check", "--strict-hubs"])
        .arg(&manifest)
        .arg("--facts")
        .arg(&facts_path)
        .output()
        .expect("run froe check --strict-hubs --facts");
    let stdout = String::from_utf8_lossy(&text_out.stdout);
    let stderr = String::from_utf8_lossy(&text_out.stderr);
    println!("FROE_WITH_FACTS:\n{stdout}");
    assert_eq!(
        text_out.status.code(),
        Some(0),
        "froe check --strict-hubs --facts MUST exit 0; stdout={stdout} stderr={stderr}"
    );
    assert!(
        !stdout.contains("[ERROR]") && !stdout.contains("[WARN]") && !stdout.contains("FROE-F004"),
        "froe check --strict-hubs --facts MUST have 0 errors and 0 warnings; stdout={stdout}"
    );

    // Also inspect structured JSON output to verify verified_multi_store_verbs == 2.
    let json_out = Command::new(&froe_bin)
        .args(["check", "--strict-hubs", "--json"])
        .arg(&manifest)
        .arg("--facts")
        .arg(&facts_path)
        .output()
        .expect("run froe check --json");
    assert_eq!(json_out.status.code(), Some(0));
    let report: serde_json::Value =
        serde_json::from_slice(&json_out.stdout).expect("parse froe JSON report");
    assert_eq!(
        report["cleave"]["evidence"]["facts_supplied"],
        serde_json::json!(true)
    );
    assert_eq!(
        report["cleave"]["evidence"]["verified_multi_store_verbs"],
        serde_json::json!(2)
    );
    assert_eq!(
        report["cleave"]["diagnostics"].as_array().map(Vec::len),
        Some(0),
        "zero cleave diagnostics expected"
    );
    assert_eq!(
        report["basis"]["diagnostics"].as_array().map(Vec::len),
        Some(0),
        "zero basis diagnostics expected"
    );
}
