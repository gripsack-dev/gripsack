//! Spec: docs/spec/lock.md
//!
//! What a tree says about itself when it is locked: its entries and their
//! kinds for the tree rule (docs/spec/select.md), the commands it exposes,
//! and what the programs behind them need of a host. The rule is the
//! kernel's; this module reads the tree through `FsRead` and maps the
//! kernel's indexes back to paths.

use crate::fetch::elf::{self, Abi, ExecutableArch, Interpreter, WordClass};
use crate::fetch::unpack::Payload;
use crate::port::{FsRead, FsReader, Name, ObjectKind};
use gripsack_kernel::tree::{self, Entry, Kind};
use gripsack_kernel::version;
use gripsack_manifest::model::Bin;
use gripsack_manifest::names::{CommandName, RelPath, ToolName};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Seek, SeekFrom};
use std::os::unix::ffi::OsStrExt;

/// The commands of a tool: each name and the path of its program in the
/// tree.
pub type Commands = BTreeMap<CommandName, RelPath>;

/// Every entry of the tree below `root`, each with its path from the root
/// and its kind. A regular file with an executable bit is what its bytes
/// say; every other file is `Other`.
pub fn entries<F: FsRead>(fs: &F, root: &F::Dir) -> io::Result<Vec<Entry>> {
    let mut found = Vec::new();
    walk(fs, root, &[], &mut found)?;
    Ok(found)
}

fn walk<F: FsRead>(
    fs: &F,
    dir: &F::Dir,
    above: &[Vec<u8>],
    found: &mut Vec<Entry>,
) -> io::Result<()> {
    for name in fs.read_dir(dir)? {
        let mut path = above.to_vec();
        path.push(name.as_os_str().as_bytes().to_vec());
        let metadata = fs.metadata(dir, &name)?;
        match metadata.kind {
            ObjectKind::Dir => {
                found.push(Entry {
                    path: path.clone(),
                    kind: Kind::Dir,
                });
                walk(fs, &fs.open_dir(dir, &name)?, &path, found)?;
            }
            ObjectKind::File => {
                let kind = if metadata.permissions.bits() & 0o111 == 0 {
                    Kind::Other
                } else {
                    let (file, meta) = fs.open_file_with_metadata(dir, &name)?;
                    elf::kind(&mut FsReader::new(fs, file, meta.len))
                };
                found.push(Entry { path, kind });
            }
            ObjectKind::Symlink | ObjectKind::Other => found.push(Entry {
                path,
                kind: Kind::Other,
            }),
        }
    }
    Ok(())
}

/// The path of `entry` once `strip` leading directories are dropped, when
/// it is text and has something left.
fn stripped(entry: &Entry, strip: usize) -> Option<RelPath> {
    let parts: Vec<&str> = entry
        .path
        .get(strip..)?
        .iter()
        .map(|part| std::str::from_utf8(part))
        .collect::<Result<_, _>>()
        .ok()?;
    RelPath::new(&parts.join("/")).ok()
}

/// The commands the tree rule finds: for an archive the programs and
/// scripts of the first tier that has any, each under its file's name; for
/// a bare download the one file, under the tool's name, when its bytes are
/// a program or a script.
pub fn inferred(entries: &[Entry], strip: usize, payload: Payload, tool: &ToolName) -> Commands {
    let mut commands = Commands::new();
    for index in tree::commands(entries, strip) {
        let Some(path) = entries.get(index).and_then(|entry| stripped(entry, strip)) else {
            continue;
        };
        let file = path.as_str().rsplit('/').next().unwrap_or_default();
        let name = match payload {
            Payload::Bare => tool.as_str(),
            Payload::Archive => file,
        };
        if let Ok(name) = CommandName::new(name) {
            commands.insert(name, path);
        }
    }
    commands
}

/// A stated `bin` that names what the tree does not have (`E0214`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotInTree {
    /// The command that was asked for.
    pub command: CommandName,
    /// Where it was looked for.
    pub looked: Vec<String>,
}

/// The commands a stated `bin` names. A name is the file of that name in
/// `bin/`, at the root or in `usr/bin/`, the first that has one; an alias is
/// the path it gives. Either must be a file of the tree.
pub fn stated(entries: &[Entry], strip: usize, bin: &[Bin]) -> Result<Commands, NotInTree> {
    let files: BTreeSet<String> = entries
        .iter()
        .filter(|entry| !matches!(entry.kind, Kind::Dir))
        .filter_map(|entry| stripped(entry, strip))
        .map(|path| path.as_str().to_owned())
        .collect();
    let mut commands = Commands::new();
    for entry in bin {
        let (command, looked) = match entry {
            Bin::Name(name) => (
                name,
                vec![
                    format!("bin/{name}"),
                    name.to_string(),
                    format!("usr/bin/{name}"),
                ],
            ),
            Bin::Alias { name, path } => (name, vec![path.to_string()]),
            // Command launchers are recorded in `[tool.linux-x86_64.launch]`,
            // never as direct `bin` symlinks (#611).
            Bin::Launcher { .. } => continue,
        };
        let found = looked
            .iter()
            .find(|path| files.contains(*path))
            .and_then(|path| RelPath::new(path).ok());
        match found {
            Some(path) => commands.insert(command.clone(), path),
            None => {
                return Err(NotInTree {
                    command: command.clone(),
                    looked,
                });
            }
        };
    }
    Ok(commands)
}

/// What the programs of a tool need of the host that runs them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Needs {
    /// A program is dynamically linked for musl.
    pub musl: bool,
    /// A program is dynamically linked for glibc.
    pub gnu: bool,
    /// The parts of the most glibc a program needs; empty when none needs
    /// any.
    pub glibc: Vec<u64>,
    /// The shared libraries the programs take from the host: needed by
    /// name, not part of the C library and not a file of the tree.
    pub libraries: Vec<String>,
}

/// A program no Linux x86_64 host can run as it is (`E0223`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Foreign {
    /// The program's path in the tree.
    pub path: String,
    /// What is wrong with it.
    pub why: String,
}

/// The libraries that are the C library itself: what `glibc` in the lock
/// stands for, and musl's one library.
const C_LIBRARY: &[&str] = &[
    "libc.so.6",
    "libm.so.6",
    "libdl.so.2",
    "libpthread.so.0",
    "librt.so.1",
    "libutil.so.1",
    "libresolv.so.2",
    "libanl.so.1",
    "ld-linux-x86-64.so.2",
    "libc.so",
    "libc.musl-x86_64.so.1",
];

fn open<'a, F: FsRead>(
    fs: &'a F,
    root: &F::Dir,
    path: &RelPath,
) -> io::Result<Option<FsReader<'a, F>>> {
    let mut parts: Vec<&str> = path.as_str().split('/').collect();
    let Some(last) = parts.pop() else {
        return Ok(None);
    };
    let mut held: Option<F::Dir> = None;
    for part in parts {
        let name = Name::new(part)?;
        let current = held.as_ref().unwrap_or(root);
        if fs.metadata(current, &name)?.kind != ObjectKind::Dir {
            return Ok(None);
        }
        held = Some(fs.open_dir(current, &name)?);
    }
    let name = Name::new(last)?;
    let current = held.as_ref().unwrap_or(root);
    if fs.metadata(current, &name)?.kind != ObjectKind::File {
        return Ok(None);
    }
    let (file, meta) = fs.open_file_with_metadata(current, &name)?;
    Ok(Some(FsReader::new(fs, file, meta.len)))
}

/// Read the ELF facts of the programs behind `commands`, in the tree below
/// `root` whose entries are `entries` (after `strip`). A script, a link and
/// a file that is no program need nothing that is read here.
pub fn needs<F: FsRead>(
    fs: &F,
    root: &F::Dir,
    entries: &[Entry],
    commands: &Commands,
) -> io::Result<Result<Needs, Foreign>> {
    let in_tree: BTreeSet<&[u8]> = entries
        .iter()
        .filter(|entry| !matches!(entry.kind, Kind::Dir))
        .filter_map(|entry| entry.path.last().map(Vec::as_slice))
        .collect();
    let mut needs = Needs::default();
    let mut libraries = BTreeSet::new();
    let paths: BTreeSet<&RelPath> = commands.values().collect();
    for path in paths {
        let Some(mut source) = open(fs, root, path)? else {
            continue;
        };
        if !matches!(elf::kind(&mut source), Kind::Program) {
            continue;
        }
        source.seek(SeekFrom::Start(0))?;
        let foreign = |why: String| Foreign {
            path: path.to_string(),
            why,
        };
        let metadata = match elf::classify(&mut source) {
            Ok(metadata) => metadata,
            Err(error) => return Ok(Err(foreign(error.to_string()))),
        };
        if metadata.class != Some(WordClass::SixtyFour)
            || metadata.arch != Some(ExecutableArch::X86_64)
        {
            return Ok(Err(foreign(String::from(
                "it is not a program for Linux x86_64",
            ))));
        }
        match &metadata.interpreter {
            None => {}
            Some(Interpreter::Loader(loader)) => match elf::loader_abi(loader) {
                Some(Abi::Gnu) => needs.gnu = true,
                Some(Abi::Musl) => needs.musl = true,
                None => {
                    return Ok(Err(foreign(format!(
                        "it names the loader `{}`, which is neither glibc's nor musl's",
                        loader.to_string_lossy()
                    ))));
                }
            },
            Some(Interpreter::Shebang { .. }) => continue,
        }
        let most = elf::glibc_need(&metadata);
        if version::greater(&most, &needs.glibc) {
            needs.glibc = most;
        }
        for library in &metadata.needed_libraries {
            let Some(name) = library.to_str() else {
                continue;
            };
            if !C_LIBRARY.contains(&name) && !in_tree.contains(name.as_bytes()) {
                libraries.insert(name.to_owned());
            }
        }
    }
    needs.libraries = libraries.into_iter().collect();
    Ok(Ok(needs))
}
