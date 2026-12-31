//! Spec: docs/spec/store.md
//!
//! What `fstat` and `lstat` say, as the port says it. No effect (D-0122).

use gripsack_engine::port::{Metadata, ObjectId, ObjectKind, Permissions};
use tauten::cap::DirStat;

pub(super) fn metadata(stat: DirStat) -> Metadata {
    let kind = if stat.is_file {
        ObjectKind::File
    } else if stat.is_dir {
        ObjectKind::Dir
    } else if stat.is_symlink {
        ObjectKind::Symlink
    } else {
        ObjectKind::Other
    };
    Metadata {
        kind,
        len: stat.len,
        permissions: Permissions::new(stat.mode),
        object: ObjectId {
            filesystem: stat.dev,
            inode: stat.ino,
        },
        modified: Some(stat.mtime),
        links: Some(stat.nlink),
        allocated: Some(stat.blocks.saturating_mul(512)),
    }
}
