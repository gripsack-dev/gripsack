//! Spec: docs/spec/store.md
//!
//! Fetching and unpacking: verified download, hardened unpacking through the
//! `Fs` port, ELF facts, the Conda helper protocol.
//!
//! Each carried module is enabled here when it builds again:
//! unpack, download, git, elf, platform, archive_root, conda.

pub mod archive_root;
pub mod bearer;
pub mod conda;
pub mod download;
pub mod elf;
pub mod git;
pub mod limits;
pub mod platform;
pub mod unpack;
