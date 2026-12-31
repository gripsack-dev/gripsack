//! Spec: docs/spec/store.md
//!
//! [`Fs`] over the `*at` syscalls (rustix), one directory descriptor
//! per pinned directory.
use super::found;
use crate::authority::Files;
use gripsack_engine::port::{Fs, FsRead, Metadata, Name, Permissions};
use rustix::fs::Mode;
use rustix::io::Errno;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use tauten::cap::WriteDirFd;

/// The real filesystem below the root it was given (#910).
#[derive(Debug, Clone)]
pub struct RealFs(Files);

/// A read-only directory descriptor: a valid `*at` base and fsync-able,
/// unlike Linux's `O_PATH` handles.
///
/// The one exception is a directory this user may search and not list
/// (`0711` to anyone but its owner): [`FsRead::open_dir`] pins it with
/// `O_PATH`. Its entries are reached by name; listing it is refused with
/// `EACCES`, as the directory itself says, and it cannot be synced or given
/// a mode, which only its owner could do anyway.
#[derive(Debug)]
pub struct RealDir(WriteDirFd);

#[derive(Debug)]
pub struct RealFile(File);

impl RealFs {
    /// The root is a descriptor already: every operation is relative to one.
    pub fn new(files: &Files) -> Self {
        Self(files.clone())
    }
}

/// The most bytes [`FsRead::read_chunks`] holds at once.
const READ_CHUNK: usize = 64 * 1024;

/// Threads [`RealFs::sync_files`] spreads its barriers over.
const SYNC_WORKERS: usize = 8;

fn mode(permissions: Permissions) -> Mode {
    Mode::from_raw_mode(permissions.bits())
}

impl FsRead for RealFs {
    type Dir = RealDir;
    type File = RealFile;

    fn root(&self) -> io::Result<RealDir> {
        Ok(RealDir(self.0.root.0.clone()))
    }

    fn open_dir(&self, parent: &RealDir, name: &Name) -> io::Result<RealDir> {
        Ok(RealDir(parent.0.open_dir(name.as_entry())?))
    }

    /// A FIFO at `name` is refused instead of blocking until a writer
    /// appears.
    fn open_file_with_metadata(
        &self,
        parent: &RealDir,
        name: &Name,
    ) -> io::Result<(RealFile, Metadata)> {
        let (file, stat) = parent.0.open_file_with_stat(name.as_entry())?;
        Ok((RealFile(file), found::metadata(stat)))
    }

    fn read_file(&self, file: &RealFile) -> io::Result<Vec<u8>> {
        const MAX_PREALLOC: usize = 64 * 1024 * 1024;
        let capacity = rustix::fs::fstat(&file.0)
            .ok()
            .and_then(|stat| usize::try_from(stat.st_size).ok())
            .map_or(0, |len| len.min(MAX_PREALLOC));
        let mut out = Vec::with_capacity(capacity);
        self.read_chunks(file, &mut |chunk| out.extend_from_slice(chunk))?;
        Ok(out)
    }

    fn read_chunks(&self, file: &RealFile, each: &mut dyn FnMut(&[u8])) -> io::Result<()> {
        let mut chunk = [0u8; READ_CHUNK];
        let mut offset = 0u64;
        loop {
            match rustix::io::pread(&file.0, &mut chunk, offset) {
                Ok(0) => return Ok(()),
                Ok(n) => {
                    let read = chunk.get(..n).ok_or(Errno::IO)?;
                    each(read);
                    offset = offset.saturating_add(n as u64);
                }
                Err(Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn read_at(&self, file: &RealFile, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match rustix::io::pread(&file.0, &mut *buf, offset) {
                Ok(n) => return Ok(n),
                Err(Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn read_link(&self, parent: &RealDir, name: &Name) -> io::Result<PathBuf> {
        Ok(parent.0.read_link(name.as_entry())?)
    }

    fn metadata(&self, parent: &RealDir, name: &Name) -> io::Result<Metadata> {
        Ok(found::metadata(parent.0.lstat(name.as_entry())?))
    }

    fn read_dir(&self, dir: &RealDir) -> io::Result<Vec<Name>> {
        Ok(dir.0.read_dir()?.into_iter().map(Name::from).collect())
    }
}

impl Fs for RealFs {
    /// D-0099: no production mount is admitted before independent review
    /// (#697). No pathname, mountinfo read, configuration or env override.
    fn prefix_link_admitted(
        &self,
        _stage: &RealDir,
        _source: &RealDir,
        _destination: &RealDir,
    ) -> bool {
        false
    }

    fn scratch_nonce(&self) -> io::Result<u64> {
        self.0.entropy.u64().map_err(io::Error::other)
    }

    fn create_dir(
        &self,
        parent: &RealDir,
        name: &Name,
        permissions: Permissions,
    ) -> io::Result<()> {
        Ok(parent.0.mkdir(name.as_entry(), permissions.bits())?)
    }

    fn remove_dir(&self, parent: &RealDir, name: &Name) -> io::Result<()> {
        Ok(parent.0.rmdir(name.as_entry())?)
    }

    fn create_file(
        &self,
        parent: &RealDir,
        name: &Name,
        permissions: Permissions,
    ) -> io::Result<RealFile> {
        Ok(RealFile(
            parent
                .0
                .create_file_new(name.as_entry(), permissions.bits())?,
        ))
    }

    fn write(&self, file: &mut RealFile, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            match rustix::io::write(&file.0, bytes) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => bytes = &bytes[n..],
                Err(Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    fn set_mode(&self, file: &RealFile, permissions: Permissions) -> io::Result<()> {
        Ok(rustix::fs::fchmod(&file.0, mode(permissions))?)
    }

    fn set_dir_mode(&self, dir: &RealDir, permissions: Permissions) -> io::Result<()> {
        Ok(dir.0.set_mode(permissions.bits())?)
    }

    fn sync_file(&self, file: &RealFile) -> io::Result<()> {
        // assume: A2
        Ok(rustix::fs::fsync(&file.0)?)
    }

    fn sync_files(&self, files: &[RealFile]) -> io::Result<()> {
        // assume: A2. Concurrent fsyncs share journal commits: on WSL2 ext4,
        // 2,000 small files took 3.83 s one after another, 0.92 s eight at a
        // time (#770).
        if files.len() < 2 {
            return files.iter().try_for_each(|file| self.sync_file(file));
        }
        let width = SYNC_WORKERS.min(files.len());
        let part = files.len().div_ceil(width);
        std::thread::scope(|scope| {
            let workers: Vec<_> = files
                .chunks(part)
                .map(|chunk| {
                    scope
                        .spawn(move || chunk.iter().try_for_each(|file| rustix::fs::fsync(&file.0)))
                })
                .collect();
            let mut result = Ok(());
            for worker in workers {
                let synced = worker
                    .join()
                    .map_err(|_| io::Error::other("a sync worker panicked"))?;
                if result.is_ok() {
                    result = synced.map_err(io::Error::from);
                }
            }
            result
        })
    }

    fn sync_dir(&self, dir: &RealDir) -> io::Result<()> {
        // assume: A2
        Ok(dir.0.sync()?)
    }

    fn sync_dirs(&self, dirs: &[&RealDir]) -> io::Result<()> {
        // assume: A2. Concurrent directory fsyncs share journal commits (#860),
        // mirroring RealFs::sync_files (#770).
        if dirs.len() < 2 {
            return dirs.iter().try_for_each(|dir| self.sync_dir(dir));
        }
        let width = SYNC_WORKERS.min(dirs.len());
        let part = dirs.len().div_ceil(width);
        std::thread::scope(|scope| {
            let workers: Vec<_> = dirs
                .chunks(part)
                .map(|chunk| scope.spawn(move || chunk.iter().try_for_each(|dir| dir.0.sync())))
                .collect();
            let mut result = Ok(());
            for worker in workers {
                let synced = worker
                    .join()
                    .map_err(|_| io::Error::other("a sync worker panicked"))?;
                if result.is_ok() {
                    result = synced.map_err(io::Error::from);
                }
            }
            result
        })
    }

    fn rename(
        &self,
        from_dir: &RealDir,
        from: &Name,
        to_dir: &RealDir,
        to: &Name,
    ) -> io::Result<()> {
        // assume: A1
        Ok(from_dir
            .0
            .rename_to(from.as_entry(), &to_dir.0, to.as_entry())?)
    }

    fn rename_noreplace(
        &self,
        from_dir: &RealDir,
        from: &Name,
        to_dir: &RealDir,
        to: &Name,
    ) -> io::Result<()> {
        // assume: A1
        Ok(from_dir
            .0
            .rename_noreplace_to(from.as_entry(), &to_dir.0, to.as_entry())?)
    }

    fn exchange(
        &self,
        first_dir: &RealDir,
        first: &Name,
        second_dir: &RealDir,
        second: &Name,
    ) -> io::Result<()> {
        // assume: A1
        Ok(first_dir
            .0
            .rename_exchange_to(first.as_entry(), &second_dir.0, second.as_entry())?)
    }

    fn unlink(&self, parent: &RealDir, name: &Name) -> io::Result<()> {
        Ok(parent.0.unlink(name.as_entry())?)
    }

    fn symlink(&self, parent: &RealDir, name: &Name, target: &Path) -> io::Result<()> {
        Ok(parent.0.symlink(target, name.as_entry())?)
    }

    fn hard_link(
        &self,
        from_dir: &RealDir,
        from: &Name,
        to_dir: &RealDir,
        to: &Name,
    ) -> io::Result<()> {
        Ok(from_dir
            .0
            .link_to(from.as_entry(), &to_dir.0, to.as_entry())?)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use gripsack_engine::port::ObjectKind;
    use rustix::fs::FileType;

    #[test]
    fn open_file_refuses_a_fifo_without_blocking() {
        let home = tempfile::tempdir().unwrap();
        let fs = RealFs::new(
            &crate::authority::authority()
                .files()
                .at(home.path())
                .unwrap(),
        );
        let root = fs.root().unwrap();
        let fifo = Name::new("pipe").unwrap();
        rustix::fs::mknodat(
            &root.0,
            fifo.as_os_str(),
            FileType::Fifo,
            Mode::from_raw_mode(0o600),
            0,
        )
        .unwrap();
        assert_eq!(fs.metadata(&root, &fifo).unwrap().kind, ObjectKind::Other);
        assert_eq!(
            fs.open_file(&root, &fifo).unwrap_err().raw_os_error(),
            Some(Errno::INVAL.raw_os_error())
        );
    }

    // claim: CLI-8
    // #547: a directory that may be searched and not listed is passed
    // through by name. To its owner that is `0311`; to anyone else, `0711`.
    #[test]
    fn a_directory_that_is_searchable_and_not_readable_is_passed_through() {
        let home = tempfile::tempdir().unwrap();
        let fs = RealFs::new(
            &crate::authority::authority()
                .files()
                .at(home.path())
                .unwrap(),
        );
        let root = fs.root().unwrap();
        let name = |text: &str| Name::new(text).unwrap();
        fs.create_dir(&root, &name("closed"), Permissions::new(0o755))
            .unwrap();
        let closed = fs.open_dir(&root, &name("closed")).unwrap();
        fs.create_dir(&closed, &name("project"), Permissions::new(0o755))
            .unwrap();
        let project = fs.open_dir(&closed, &name("project")).unwrap();
        let mut file = fs
            .create_file(&project, &name("gripsack.toml"), Permissions::new(0o644))
            .unwrap();
        fs.write(&mut file, b"[tools]\n").unwrap();
        fs.set_dir_mode(&closed, Permissions::new(0o311)).unwrap();

        let closed = fs.open_dir(&root, &name("closed")).unwrap();
        assert_eq!(
            fs.metadata(&closed, &name("project")).unwrap().kind,
            ObjectKind::Dir
        );
        let project = fs.open_dir(&closed, &name("project")).unwrap();
        assert_eq!(
            fs.read(&project, &name("gripsack.toml")).unwrap(),
            b"[tools]\n"
        );
        assert_eq!(fs.read_dir(&project).unwrap(), [name("gripsack.toml")]);
        // Root lists any directory; an ordinary user is refused, with the
        // error of the directory and not of the handle.
        if rustix::process::geteuid().as_raw() != 0 {
            assert_eq!(
                fs.read_dir(&closed).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
        }
        // So that the temporary directory can be removed.
        std::fs::set_permissions(
            home.path().join("closed"),
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
    }
}
