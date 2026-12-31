//! Spec: docs/spec/deploy.md
//!
//! Observing a destination without following a link at it: `Stable` for the
//! link whose target is the destination's own path under `current/`, a
//! `Node` (its one-entry tree digest, named by the destination's final
//! component, and its twelve permission bits) for any other link or a
//! regular file, a `Span` for a file that holds Gripsack's block where the
//! entry is a block, the reading of a document where it is a patch
//! ([`keys`]), and `Other` for a directory or a special file.
//!
//! A destination's directory is reached following links, as the kernel
//! does; one that does not exist holds nothing. Where the filesystem keeps
//! no permission bits (#416), a file is observed with the executable and
//! the private bit of its entry, so that its bytes alone are compared.
use super::generation::digest;
use super::keys::{self, View};
use crate::port::{Fs, FsRead, Metadata, Name, ObjectId, ObjectKind, Permissions};
use crate::store::Sha256;
use crate::store::tree::{self, Node};
use crate::workspace;
use gripsack_kernel::block;
use gripsack_kernel::deploy::{self, Live, Mode};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The state-directory file recording canonical directories whose filesystem
/// keeps no permission bits, one path per line (`#578`).
pub const MODELESS: &str = "modeless";

/// The owner word of every block (D-0019).
pub const OWNER: &[u8] = b"gripsack";

/// Where a destination is, and the names beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The destination, absolute.
    pub path: PathBuf,
    /// Its directory, absolute, as written.
    pub parent: PathBuf,
    /// Its final component.
    pub name: Name,
    /// Legacy scratch name at stage; the exclusively allocated slot in converge.
    pub temporary: Name,
    /// The target of the stable link: the destination's path under
    /// `current/`.
    pub stable: PathBuf,
}

/// `.gripsack.` and the first sixteen hexadecimal digits of the SHA-256 of
/// `bytes`.
fn hidden(bytes: &[u8]) -> io::Result<Name> {
    let digest = Sha256::of(bytes).to_string();
    let short = digest.get(..16).unwrap_or(&digest);
    Ok(Name::new(format!(".gripsack.{short}"))?)
}

/// The name of a destination's temporary (D-0031): bounded, and the same
/// after a crash.
pub fn temporary(name: &Name) -> io::Result<Name> {
    hidden(name.as_os_str().as_encoded_bytes())
}

/// The obsolete cleanup spelling, for read-only reporting of legacy paths.
///
/// # Errors
///
/// None in practice: the name is ASCII.
pub fn gone(name: &Name) -> io::Result<Name> {
    let mut bytes = b"gone\0".to_vec();
    bytes.extend_from_slice(name.as_os_str().as_encoded_bytes());
    hidden(&bytes)
}

/// `~/P` or `/P` as an absolute path.
#[tauten::pure]
pub(super) fn absolute(home: &Path, path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(path),
    }
}

impl Place {
    /// `destination` is `~/P` or `/P`; `served` is its path below a
    /// generation (`home/P`, `root/P` or `bin/NAME`).
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a destination with no final component.
    pub fn new(home: &Path, state: &Path, destination: &str, served: &str) -> io::Result<Self> {
        let path = absolute(home, destination);
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, destination.to_owned());
        let parent = path.parent().ok_or_else(invalid)?.to_path_buf();
        let name = Name::new(path.file_name().ok_or_else(invalid)?)?;
        Ok(Self {
            temporary: temporary(&name)?,
            stable: state.join("current").join(served),
            path,
            parent,
            name,
        })
    }
}

/// The digest of the tree of one entry named `name`.
#[tauten::pure]
pub fn one(name: &Name, node: Node) -> Sha256 {
    tree::digest_of(vec![tree::Entry {
        path: name.as_os_str().as_encoded_bytes().to_vec(),
        node,
    }])
}

/// The digest of a block's content, as its entry records it.
#[tauten::pure]
pub fn block_digest(content: &[u8]) -> Sha256 {
    Sha256::of(&block::normalize(content))
}

/// The content between Gripsack's markers, when the text has a block.
///
/// # Errors
///
/// `InvalidData` for markers the grammar refuses (`E0504`).
pub fn span(text: &[u8]) -> io::Result<Option<Vec<u8>>> {
    let blocks = block::scan(text, OWNER)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "a malformed block"))?;
    Ok(blocks.first().and_then(|found| {
        text.get(found.content_start..found.content_end)
            .map(<[u8]>::to_vec)
    }))
}

/// The twelve bits of a file on a filesystem that keeps them, or those of
/// its entry on one that does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bits {
    Kept,
    /// The filesystem keeps none: the entry's executable and private bit.
    Entry {
        exec: bool,
        private: bool,
    },
}

pub(super) fn twelve(meta: &Metadata) -> u16 {
    u16::try_from(meta.permissions.bits() & 0o7777).unwrap_or(0)
}

/// A link or a regular file at `dir/name`, as a `Node` named `named`.
/// `Absent` when nothing is there, `Other` for anything else.
///
/// # Errors
///
/// What the port refuses.
pub fn node<F: FsRead>(
    fs: &F,
    dir: &F::Dir,
    name: &Name,
    named: &Name,
    bits: Bits,
) -> io::Result<Live> {
    let meta = match fs.metadata(dir, name) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Live::Absent),
        Err(error) => return Err(error),
    };
    match meta.kind {
        ObjectKind::Symlink => {
            let target = fs.read_link(dir, name)?;
            Ok(Live::Node {
                object: digest(&one(
                    named,
                    Node::Link {
                        target: target.into_os_string().into_encoded_bytes(),
                    },
                )),
                perm: twelve(&meta),
            })
        }
        ObjectKind::File => {
            let (file, meta) = fs.open_file_with_metadata(dir, name)?;
            let content = Sha256::of_file(fs, &file)?;
            let (executable, perm) = match bits {
                Bits::Kept => (meta.permissions.bits() & 0o111 != 0, twelve(&meta)),
                Bits::Entry { exec, private } => (exec, deploy::bits(exec, private)),
            };
            Ok(Live::Node {
                object: digest(&one(
                    named,
                    Node::File {
                        executable,
                        content,
                    },
                )),
                perm,
            })
        }
        ObjectKind::Dir | ObjectKind::Other => Ok(Live::Other),
    }
}

/// What came out of a destination, or what a crash left under its
/// temporary's name: the stable link is Gripsack's by its target, whatever
/// name it has now; anything else is a `Node` named by the destination.
///
/// # Errors
///
/// What the port refuses.
pub fn came_out<F: FsRead>(fs: &F, dir: &F::Dir, place: &Place, bits: Bits) -> io::Result<Live> {
    let name = &place.temporary;
    match fs.metadata(dir, name) {
        Ok(meta) if meta.kind == ObjectKind::Symlink => {
            if fs.read_link(dir, name)? == place.stable {
                return Ok(Live::Stable);
            }
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Live::Absent),
        Err(error) => return Err(error),
    }
    node(fs, dir, name, &place.name, bits)
}

/// The destination as the entries of `view` see it.
///
/// # Errors
///
/// What the port refuses.
pub fn live<F: FsRead>(
    fs: &F,
    dir: &F::Dir,
    place: &Place,
    view: View<'_>,
    bits: Bits,
) -> io::Result<Live> {
    let name = &place.name;
    let meta = match fs.metadata(dir, name) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Live::Absent),
        Err(error) => return Err(error),
    };
    if meta.kind == ObjectKind::Symlink && fs.read_link(dir, name)? == place.stable {
        return Ok(Live::Stable);
    }
    let mode = view.slot().map_or(Mode::Copy, |slot| slot.mode.kernel());
    match (mode, meta.kind) {
        (Mode::Patch, ObjectKind::File) => {
            // A document that cannot be read or changed is never written.
            let reading = keys::reading(Some(&fs.read(dir, name)?), view);
            Ok(reading.map_or(Live::Other, |reading| reading.live))
        }
        (Mode::Patch, _) => Ok(Live::Other),
        (Mode::Block, ObjectKind::File) => {
            let bytes = fs.read(dir, name)?;
            match span(&bytes) {
                Ok(Some(content)) => Ok(Live::Span {
                    digest: digest(&block_digest(&content)),
                }),
                Ok(None) => Ok(Live::Absent),
                // A block the grammar cannot place is never written.
                Err(_) => Ok(Live::Other),
            }
        }
        (Mode::Link | Mode::Copy | Mode::Block | Mode::Seed | Mode::Absent, _) => {
            node(fs, dir, name, name, bits)
        }
    }
}

/// The inode at `dir/name`.
///
/// # Errors
///
/// What the port refuses.
pub fn identity<F: FsRead>(fs: &F, dir: &F::Dir, name: &Name) -> io::Result<ObjectId> {
    Ok(fs.metadata(dir, name)?.object)
}

/// A directory of the destinations: its handle and its path without a link.
pub type Reached<D> = Option<(Rc<D>, PathBuf)>;

/// The directories of the destinations, reached once each, and what was
/// learnt of their filesystems.
#[derive(Debug)]
pub struct Directories<D> {
    /// Whether a directory is probed for permission bits: only by a command
    /// that may write (`apply`, `rollback`, recovery), never by `plan`.
    probe: bool,
    reached: RefCell<BTreeMap<PathBuf, (Rc<D>, PathBuf)>>,
    modeless: RefCell<BTreeMap<PathBuf, bool>>,
}

impl<D> Directories<D> {
    pub fn new(probe: bool) -> Self {
        Self {
            probe,
            reached: RefCell::new(BTreeMap::new()),
            modeless: RefCell::new(BTreeMap::new()),
        }
    }

    /// The directory at `path` and its path without a link, if it exists.
    ///
    /// # Errors
    ///
    /// What the port refuses, but that the directory or one above it is
    /// missing or is not a directory.
    pub fn reach<F: FsRead<Dir = D>>(&self, fs: &F, path: &Path) -> io::Result<Reached<D>> {
        if let Some(found) = self.reached.borrow().get(path) {
            return Ok(Some(found.clone()));
        }
        let found = match workspace::reach(fs, path) {
            Ok(mut reached) => {
                let resolved = reached.path();
                reached.dirs.pop().map(|dir| (Rc::new(dir), resolved))
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                None
            }
            Err(error) => return Err(error),
        };
        // A missing directory is asked again: converge may make it.
        if let Some(found) = &found {
            self.reached
                .borrow_mut()
                .insert(path.to_path_buf(), found.clone());
        }
        Ok(found)
    }

    /// Whether the filesystem of `dir` keeps no permission bits: a file
    /// given `0600` and then `0755` beside the destinations reads back other
    /// bits. Asked once per directory, and only when probing.
    ///
    /// # Errors
    ///
    /// What the port refuses.
    pub fn modeless<F: Fs<Dir = D>>(&self, fs: &F, path: &Path, dir: &D) -> io::Result<bool> {
        if !self.probe {
            return Ok(false);
        }
        if let Some(known) = self.modeless.borrow().get(path) {
            return Ok(*known);
        }
        let found = probe(fs, dir)?;
        self.modeless.borrow_mut().insert(path.to_path_buf(), found);
        Ok(found)
    }

    /// The bits files at `names` in `dir` are observed with. A filesystem
    /// without permission bits reports every file as `0777`, so a directory
    /// is probed only when one of them is a regular file with exactly those
    /// bits; then, if it keeps none, the entry's two bits stand in (#416).
    ///
    /// # Errors
    ///
    /// What the port refuses.
    pub fn bits<F: Fs<Dir = D>>(
        &self,
        fs: &F,
        dir: &D,
        resolved: &Path,
        names: &[&Name],
        entry: Option<(bool, bool)>,
    ) -> io::Result<Bits> {
        let Some((exec, private)) = entry else {
            return Ok(Bits::Kept);
        };
        let mut suspect = self
            .modeless
            .borrow()
            .get(resolved)
            .copied()
            .unwrap_or(false);
        if !suspect {
            suspect = self::suspect(fs, dir, names)?;
        }
        if suspect && self.modeless(fs, resolved, dir)? {
            Ok(Bits::Entry { exec, private })
        } else {
            Ok(Bits::Kept)
        }
    }

    /// Every directory probed so far and whether its filesystem kept no
    /// permission bits.
    pub fn probed(&self) -> BTreeMap<PathBuf, bool> {
        self.modeless.borrow().clone()
    }

    /// The directories found to keep no permission bits.
    pub fn without_bits(&self) -> Vec<PathBuf> {
        self.modeless
            .borrow()
            .iter()
            .filter(|(_, modeless)| **modeless)
            .map(|(path, _)| path.clone())
            .collect()
    }
}

/// Read the directories previously recorded as keeping no permission bits
/// from `$GRIPSACK_HOME/modeless` (`#578`). Returns an empty set when absent.
///
/// # Errors
///
/// What the port refuses, except `NotFound`.
pub fn read_modeless<F: FsRead>(fs: &F, state_dir: &F::Dir) -> io::Result<BTreeSet<PathBuf>> {
    let bytes = match fs.read(state_dir, &Name::new(MODELESS)?) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(error) => return Err(error),
    };
    let text = String::from_utf8_lossy(&bytes);
    Ok(text
        .lines()
        .filter(|line| line.starts_with('/'))
        .map(PathBuf::from)
        .collect())
}

/// Update `$GRIPSACK_HOME/modeless` with the probe verdicts observed during an
/// `apply` (`#578`). Writes nothing when `probed` is empty or the recorded set
/// does not change.
///
/// # Errors
///
/// What the port refuses.
pub fn record_modeless<F: Fs>(
    fs: &F,
    state_dir: &F::Dir,
    probed: &BTreeMap<PathBuf, bool>,
) -> io::Result<()> {
    if probed.is_empty() {
        return Ok(());
    }
    let existing = read_modeless(fs, state_dir)?;
    let mut updated = existing.clone();
    for (path, &is_modeless) in probed {
        let Some(text) = path.to_str() else {
            continue;
        };
        if !text.starts_with('/') || text.contains('\n') || text.contains('\r') {
            continue;
        }
        if is_modeless {
            updated.insert(path.clone());
        } else {
            updated.remove(path);
        }
    }
    if updated == existing {
        return Ok(());
    }
    if updated.is_empty() {
        match fs.unlink(state_dir, &Name::new(MODELESS)?) {
            Ok(()) => fs.sync_dir(state_dir)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        return Ok(());
    }
    let mut body = String::new();
    for path in &updated {
        if let Some(text) = path.to_str() {
            body.push_str(text);
            body.push('\n');
        }
    }
    super::commit::replace(fs, state_dir, MODELESS, body.as_bytes())
}

/// The read-only half of the probe (D-0076): whether one of `names` in
/// `dir` is a regular file whose bits read `0777`, as every file does on a
/// filesystem that keeps no permission bits. Only then is the directory
/// probed, by `apply`; `plan`, which writes nothing, stops here.
///
/// # Errors
///
/// What the port refuses.
pub fn suspect<F: FsRead>(fs: &F, dir: &F::Dir, names: &[&Name]) -> io::Result<bool> {
    for name in names {
        match fs.metadata(dir, name) {
            Ok(meta)
                if meta.kind == ObjectKind::File && meta.permissions.bits() & 0o7777 == 0o777 =>
            {
                return Ok(true);
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(false)
}

/// The probe's own name: the hidden name of no bytes, which no
/// destination's temporary has.
pub(super) fn probe_name() -> io::Result<Name> {
    hidden(b"")
}

fn probe<F: Fs>(fs: &F, dir: &F::Dir) -> io::Result<bool> {
    let name = probe_name()?;
    let file = match fs.create_file(dir, &name, Permissions::new(0o600)) {
        Ok(file) => file,
        // An existing name is not our probe; use another exclusive slot.
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            return probe_fresh(fs, dir);
        }
        // Converge cannot write there either, and says so when it tries.
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => return Ok(false),
        Err(error) => return Err(error),
    };
    probe_bits(fs, dir, &name, file)
}

fn probe_fresh<F: Fs>(fs: &F, dir: &F::Dir) -> io::Result<bool> {
    for _ in 0..64 {
        let name = Name::new(format!(".gripsack.{:016x}", fs.scratch_nonce()?))?;
        match fs.create_file(dir, &name, Permissions::new(0o600)) {
            Ok(file) => return probe_bits(fs, dir, &name, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no vacant mode probe name",
    ))
}

fn probe_bits<F: Fs>(fs: &F, dir: &F::Dir, name: &Name, file: F::File) -> io::Result<bool> {
    let mut modeless = false;
    for bits in [0o600, 0o755] {
        fs.set_mode(&file, Permissions::new(bits))?;
        if fs.metadata(dir, name)?.permissions.bits() & 0o7777 != bits {
            modeless = true;
        }
    }
    drop(file);
    fs.unlink(dir, name)?;
    Ok(modeless)
}
