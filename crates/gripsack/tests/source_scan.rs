//! Spec: docs/spec/deploy.md
//!
//! Replace a source directory and a leaf between sibling reads, at the
//! same point on the fake and a real filesystem. No timing assumptions.

use gripsack_engine::deploy::stage::{self, Body};
use gripsack_engine::port::{Fs, FsRead, MemFs, Metadata, Name, Permissions};
use gripsack_host::fs::RealFs;
use gripsack_manifest::diag::Sources;
use gripsack_manifest::home::{Leaf, WorkspaceListing, home_plan};
use std::cell::Cell;
use std::io;
use std::path::{Path, PathBuf};

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

struct Racing<F> {
    fs: F,
    replace: Cell<bool>,
    walks: Cell<usize>,
}

impl<F: Fs> FsRead for Racing<F> {
    type Dir = F::Dir;
    type File = F::File;

    fn root(&self) -> io::Result<F::Dir> {
        self.walks.set(self.walks.get() + 1);
        self.fs.root()
    }

    fn open_dir(&self, dir: &F::Dir, child: &Name) -> io::Result<F::Dir> {
        self.fs.open_dir(dir, child)
    }

    fn open_file_with_metadata(
        &self,
        dir: &F::Dir,
        child: &Name,
    ) -> io::Result<(F::File, Metadata)> {
        let opened = self.fs.open_file_with_metadata(dir, child)?;
        if self.replace.replace(false) {
            assert_eq!(child, &name("a"));
            let root = self.fs.root()?;
            self.fs.rename(&root, &name("home"), &root, &name("old"))?;
            self.fs
                .symlink(&root, &name("home"), Path::new("replacement"))?;
            self.fs.unlink(dir, &name("b"))?;
            self.fs.symlink(dir, &name("b"), Path::new("dangling"))?;
        }
        Ok(opened)
    }

    fn read_file(&self, file: &F::File) -> io::Result<Vec<u8>> {
        self.fs.read_file(file)
    }

    fn read_link(&self, dir: &F::Dir, child: &Name) -> io::Result<PathBuf> {
        self.fs.read_link(dir, child)
    }

    fn metadata(&self, dir: &F::Dir, child: &Name) -> io::Result<Metadata> {
        self.fs.metadata(dir, child)
    }

    fn read_dir(&self, dir: &F::Dir) -> io::Result<Vec<Name>> {
        self.fs.read_dir(dir)
    }
}

fn race(fs: impl Fs) {
    let root = fs.root().unwrap();
    for parent in ["home", "replacement"] {
        fs.create_dir(&root, &name(parent), Permissions::new(0o700))
            .unwrap();
        let dir = fs.open_dir(&root, &name(parent)).unwrap();
        for child in ["a", "b"] {
            let mut file = fs
                .create_file(&dir, &name(child), Permissions::new(0o600))
                .unwrap();
            fs.write(&mut file, parent.as_bytes()).unwrap();
            if parent == "replacement" {
                fs.set_mode(&file, Permissions::new(0o700)).unwrap();
            }
        }
    }
    let mut sources = Sources::new();
    let manifest = gripsack_manifest::read(sources.add("gripsack.toml", ""), "").unwrap();
    let text = "version = 1\n";
    let lock = gripsack_manifest::lock::read(sources.add("gripsack.lock", text), text).unwrap();
    let mut listing = WorkspaceListing::new();
    for path in ["home/a", "home/b"] {
        listing.leaf(path, Leaf::File { executable: false });
    }
    let plan = home_plan(&manifest, &lock, None, &listing).unwrap();
    let racing = Racing {
        fs,
        replace: Cell::new(true),
        walks: Cell::new(0),
    };
    let scan = || {
        let result = stage::planned(
            &racing,
            &plan,
            Path::new("/state"),
            Path::new("/user"),
            Path::new("/"),
        )
        .unwrap();
        assert_eq!(racing.walks.replace(0), 1);
        result
            .publish
            .into_iter()
            .map(|p| p.body)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        scan(),
        [
            Body::File {
                bytes: b"home".to_vec(),
                executable: false
            },
            Body::Link {
                target: PathBuf::from("dangling")
            },
        ]
    );
    assert_eq!(
        scan(),
        vec![
            Body::File {
                bytes: b"replacement".to_vec(),
                executable: true
            };
            2
        ]
    );
}

// claim: DEP-44
#[test]
fn siblings_share_only_the_parent() {
    race(MemFs::new());
    let root = tempfile::tempdir().unwrap();
    race(RealFs::new(root.path()));
}
