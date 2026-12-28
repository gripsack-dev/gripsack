//! Spec: docs/spec/store.md
//!
//! Ring 2 `fs_exec::run` tests (`#843`): verifies that every canonical
//! `gripsack_kernel::fs_plan` compiler executes cleanly against `MemFs` and
//! that ill-formed plans are refused before performing any filesystem effect.

use gripsack_engine::fs_exec::{self, Slots};
use gripsack_engine::port::{Fs, FsRead, MemFs, Name, Permissions};
use gripsack_kernel::fs_plan::{self, Op};
use std::io;

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

#[test]
fn ill_formed_plan_performs_zero_effects() {
    let fs = MemFs::new();
    let root = fs.root().unwrap();
    fs.create_dir(&root, &name("staging"), Permissions::new(0o700))
        .unwrap();
    fs.create_dir(&root, &name("store"), Permissions::new(0o711))
        .unwrap();
    let staging = fs.open_dir(&root, &name("staging")).unwrap();
    let store = fs.open_dir(&root, &name("store")).unwrap();

    let mut slots = Slots::new();
    let staging_slot = slots.push_dir(&staging).unwrap();
    let store_slot = slots.push_dir(&store).unwrap();
    let tmp = slots.push_name(name("tmp")).unwrap();
    let pub_name = slots.push_name(name("pub")).unwrap();
    let payload = slots.push_bytes(b"unflushed").unwrap();

    // Missing SyncFile before RenameNoReplace into published root.
    let bad_ops = [
        Op::WriteTemp {
            dir: staging_slot,
            name: tmp,
            content: payload,
            mode: 0o600,
        },
        Op::RenameNoReplace {
            src_dir: staging_slot,
            src_name: tmp,
            dst_dir: store_slot,
            dst_name: pub_name,
        },
    ];
    let before = fs.effects();
    let err = fs_exec::run(&fs, &bad_ops, &[store_slot], &mut slots).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert_eq!(fs.effects(), before, "rejected plan must perform no IO");
}

#[test]
fn canonical_plans_execute_through_fs_exec() {
    let fs = MemFs::new();
    let root = fs.root().unwrap();
    fs.create_dir(&root, &name("staging"), Permissions::new(0o700))
        .unwrap();
    fs.create_dir(&root, &name("store"), Permissions::new(0o711))
        .unwrap();
    fs.create_dir(&root, &name("captures"), Permissions::new(0o700))
        .unwrap();
    fs.create_dir(&root, &name("home"), Permissions::new(0o755))
        .unwrap();
    let staging = fs.open_dir(&root, &name("staging")).unwrap();
    let store = fs.open_dir(&root, &name("store")).unwrap();
    let captures = fs.open_dir(&root, &name("captures")).unwrap();
    let home = fs.open_dir(&root, &name("home")).unwrap();

    // 1. publish_cross_dir_plan
    fs.create_dir(&staging, &name("s1"), Permissions::new(0o700))
        .unwrap();
    let s1 = fs.open_dir(&staging, &name("s1")).unwrap();
    {
        let mut slots = Slots::new();
        let st_dir = slots.push_dir(&staging).unwrap();
        let s1_dir = slots.push_dir(&s1).unwrap();
        let pub_dir = slots.push_dir(&store).unwrap();
        let s1_name = slots.push_name(name("s1")).unwrap();
        let obj_name = slots.push_name(name("obj1")).unwrap();
        let ops = fs_plan::publish_cross_dir_plan(st_dir, s1_dir, s1_name, pub_dir, obj_name);
        fs_exec::run(&fs, &ops, &[pub_dir], &mut slots).unwrap();
        assert_eq!(
            fs.metadata(&store, &name("obj1")).unwrap().permissions,
            Permissions::new(0o555)
        );
    }

    // 2. publish_beside_plan
    fs.create_dir(&store, &name(".staged-0"), Permissions::new(0o700))
        .unwrap();
    let b0 = fs.open_dir(&store, &name(".staged-0")).unwrap();
    {
        let mut slots = Slots::new();
        let pub_dir = slots.push_dir(&store).unwrap();
        let b0_dir = slots.push_dir(&b0).unwrap();
        let b0_name = slots.push_name(name(".staged-0")).unwrap();
        let obj_name = slots.push_name(name("obj2")).unwrap();
        let ops = fs_plan::publish_beside_plan(pub_dir, b0_dir, b0_name, obj_name, true);
        fs_exec::run(&fs, &ops, &[pub_dir], &mut slots).unwrap();
        assert_eq!(
            fs.metadata(&store, &name("obj2")).unwrap().permissions,
            Permissions::new(0o555)
        );
    }

    // 3. repair_exchange_plan
    fs.create_dir(&store, &name(".staged-rep"), Permissions::new(0o700))
        .unwrap();
    let rep = fs.open_dir(&store, &name(".staged-rep")).unwrap();
    let rep_id = fs.metadata(&store, &name(".staged-rep")).unwrap().object;
    {
        let mut slots = Slots::new();
        let pub_dir = slots.push_dir(&store).unwrap();
        let rep_dir = slots.push_dir(&rep).unwrap();
        let sib = slots.push_name(name(".staged-rep")).unwrap();
        let tgt = slots.push_name(name("obj1")).unwrap();
        let ops = fs_plan::repair_exchange_plan(pub_dir, rep_dir, sib, tgt);
        fs_exec::run(&fs, &ops, &[pub_dir], &mut slots).unwrap();
        assert_eq!(fs.metadata(&store, &name("obj1")).unwrap().object, rep_id);
    }

    // 4. sweep_retire_plan (with remove_after = true)
    let obj2_dir = fs.open_dir(&store, &name("obj2")).unwrap();
    {
        let mut slots = Slots::new();
        let pub_dir = slots.push_dir(&store).unwrap();
        let tgt_dir = slots.push_dir(&obj2_dir).unwrap();
        let st_dir = slots.push_dir(&staging).unwrap();
        let tgt_name = slots.push_name(name("obj2")).unwrap();
        let st_name = slots.push_name(name("gc-0")).unwrap();
        let ops = fs_plan::sweep_retire_plan(pub_dir, tgt_dir, tgt_name, st_dir, st_name, true);
        fs_exec::run(&fs, &ops, &[pub_dir], &mut slots).unwrap();
        assert!(fs.metadata(&store, &name("obj2")).is_err());
        assert!(fs.metadata(&staging, &name("gc-0")).is_err());
    }

    // 5. capture_turn_plan
    fs.create_dir(&home, &name("mydir"), Permissions::new(0o755))
        .unwrap();
    {
        let mut slots = Slots::new();
        let cap_dir = slots.push_dir(&captures).unwrap();
        let home_dir = slots.push_dir(&home).unwrap();
        let intent = slots.push_name(name("intent")).unwrap();
        let live = slots.push_name(name("mydir")).unwrap();
        let aside = slots.push_name(name("mydir.aside")).unwrap();
        let retained = slots.push_name(name("retained")).unwrap();
        let intent_bytes = slots.push_bytes(b"planned").unwrap();
        let retained_bytes = slots.push_bytes(b"retained").unwrap();
        let ops = fs_plan::capture_turn_plan(&fs_plan::CaptureTurn {
            captures_dir: cap_dir,
            home_dir,
            intent_name: intent,
            intent_content: intent_bytes,
            live_name: live,
            aside_name: aside,
            retained_name: retained,
            retained_content: retained_bytes,
        });
        fs_exec::run(&fs, &ops, &[home_dir], &mut slots).unwrap();
        assert!(fs.metadata(&home, &name("mydir")).is_err());
        assert!(fs.metadata(&home, &name("mydir.aside")).is_ok());
        assert_eq!(fs.read(&captures, &name("intent")).unwrap(), b"planned");
        assert_eq!(fs.read(&captures, &name("retained")).unwrap(), b"retained");
    }
}
