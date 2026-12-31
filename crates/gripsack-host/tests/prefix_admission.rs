//! Spec: docs/spec/architecture.md
//! Shipping adapter test, not a classifier for a future allowlist. Run the
//! same assertion with the process's actual mount table and, where Linux
//! permits private mount namespaces, with the table replaced at /proc/self.
use gripsack_engine::port::{Fs, FsRead};
use gripsack_host::fs::RealFs;
use std::{fs, process::Command};

#[test]
fn real_parents_are_never_admitted() {
    if let Some(path) = std::env::var_os("TEST_EXPECT_MOUNTINFO_FIXTURE") {
        assert_eq!(
            fs::read("/proc/self/mountinfo").unwrap(),
            fs::read(path).unwrap()
        );
    }
    let base = tempfile::tempdir().unwrap();
    let fs = RealFs::new(
        &gripsack_host::authority::Files::acquire()
            .unwrap()
            .at(base.path())
            .unwrap(),
    );
    let stage = fs.root().unwrap();
    let package = fs.root().unwrap();
    assert!(!fs.prefix_link_admitted(&stage, &package, &stage));
}

#[test]
fn captured_and_mutated_mount_tables() {
    // Docker's normal seccomp policy denies unshare: the unconditional test
    // above still exercises its *real* overlay or bind mount. No privilege
    // escalation. The fixture suite additionally runs in a user namespace.
    let command = || {
        let mut c = Command::new("unshare");
        c.args(["-Urm"]);
        c
    };
    if !command()
        .arg("true")
        .output()
        .is_ok_and(|r| r.status.success())
    {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let record = dir.path().join("mountinfo");
    let exe = std::env::current_exe().unwrap();
    for input in [
        // Captured WSL2 VHD, DrvFS, whole-filesystem and subdirectory binds.
        "85 69 8:48 / / rw,relatime - ext4 /dev/sdd rw,discard,errors=remount-ro,data=ordered",
        r"138 85 0:72 / /mnt/b rw,noatime - 9p B:\134 rw,aname=drvfs;path=B:\;uid=1000;gid=1000;symlinkroot=/mnt/,cache=0x5,access=client,msize=65536,trans=fd,rfd=6,wfd=6",
        "87 86 8:48 / /mnt/wslg/distro ro,relatime shared:3 - ext4 /dev/sdd rw,discard,errors=remount-ro,data=ordered",
        "274 85 8:48 /var/lib/docker /var/lib/docker rw,relatime shared:293 - ext4 /dev/sdd rw,discard,errors=remount-ro,data=ordered",
        // XFS row from moby/sys mountinfo/mountinfo_linux_test.go.
        "34 15 8:18 / /mnt/xfs rw,noatime,nodiratime - xfs /dev/sdb2 rw,attr2,inode64,noquota",
        // Synthetic contrasts, not observations of those filesystems here.
        "10 1 0:30 / / rw - overlay overlay rw,lowerdir=/lower,upperdir=/upper,workdir=/work",
        "10 1 0:30 /vol / rw - btrfs /dev/vdb rw,subvol=/vol",
        "85 69 8:48 / / rw - ext4 /dev/sdd rw,data=ordered,barrier=1\n86 85 8:48 / /store/p rw - ext4 /dev/sdd rw,data=ordered,barrier=1",
        "85 69 8:48 / / rw - ext4 /dev/sdd rw,unknown_option",
        "malformed",
        "",
    ] {
        fs::write(&record, input).unwrap();
        let out = command().args(["sh", "-ec", r#"mount --bind "$1" /proc/$$/mountinfo; exec "$2" --exact real_parents_are_never_admitted"#, "sh"]).arg(&record).arg(&exe).env("TEST_EXPECT_MOUNTINFO_FIXTURE", &record).output().unwrap();
        assert!(
            out.status.success(),
            "{input}: {} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
