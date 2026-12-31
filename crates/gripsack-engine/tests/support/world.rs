//! Spec: docs/spec/lock.md
//!
//! A machine for the lock driver's tests: a workspace and a state directory
//! on a `MemFs`, a GitHub that is a `MemNet`, and ELF programs built byte by
//! byte so a test can say what a program needs of its host.

use gripsack_engine::env;
use gripsack_engine::fetch::conda::helper::HelperProcess;
use gripsack_engine::fetch::conda::protocol::{
    self, DownloadedFile, DownloadedResponse, Request as CondaRequest, Response, SolvedPackage,
    SolvedResponse,
};
use gripsack_engine::fetch::limits::FetchLimits;
use gripsack_engine::lock::driver::{self, DownloadPolicy, LockCaps, Mode, Outcome, Request};
use gripsack_engine::port::{
    Fs, FsRead, Host, MemDir, MemFs, MemLocks, MemNet, MemSpawn, MemSpool, Name, NetSettings,
    Permissions, Status,
};
use gripsack_engine::store::Sha256;
use gripsack_engine::workspace::{Kind, Workspace};
use gripsack_kernel::mirror::Rule;
use gripsack_manifest::diag::{Code, Report, Sources};
use gripsack_manifest::names::EnvName;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub const WORKSPACE: &str = "/ws";
pub const STATE: &str = "/state";
/// Where the machine's Conda helper is: `GRIPSACK_CONDA_HELPER`.
pub const HELPER: &str = "/opt/gripsack/gripsack-conda";
/// The channel a Conda tool declares none of.
pub const FORGE: &str = "https://conda.anaconda.org/conda-forge";

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// The directory at `path`, every missing one created on the way.
pub fn dir(fs: &MemFs, path: &str) -> MemDir {
    let mut current = fs.root().unwrap();
    for part in path.split('/').filter(|part| !part.is_empty()) {
        let part = name(part);
        if fs.metadata(&current, &part).is_err() {
            fs.create_dir(&current, &part, Permissions::new(0o755))
                .unwrap();
        }
        current = fs.open_dir(&current, &part).unwrap();
    }
    current
}

/// Write `bytes` to `path` with `mode`, replacing what is there.
pub fn file(fs: &MemFs, path: &str, bytes: &[u8], mode: u32) {
    let (parent, leaf) = path.rsplit_once('/').unwrap();
    let parent = dir(fs, parent);
    let leaf = name(leaf);
    let _ = fs.unlink(&parent, &leaf);
    let mut file = fs
        .create_file(&parent, &leaf, Permissions::new(mode))
        .unwrap();
    fs.write(&mut file, bytes).unwrap();
    fs.set_mode(&file, Permissions::new(mode)).unwrap();
}

/// A machine with the glibc `glibc`, no host library and the state
/// directory at [`STATE`].
pub fn host(glibc: Option<(u32, u32)>) -> Host {
    Host::new(
        [
            ("HOME", "/home/u"),
            ("PATH", "/usr/bin"),
            ("GRIPSACK_HOME", STATE),
            ("GRIPSACK_CONDA_HELPER", HELPER),
        ]
        .map(|(name, value)| (name.into(), value.into())),
        glibc,
        [PathBuf::from("/usr/lib")],
    )
}

/// One workspace at [`WORKSPACE`] and the fakes a lock runs against.
pub struct World {
    /// Shared, so a fake program can write where it was started.
    pub fs: Arc<MemFs>,
    pub spawn: MemSpawn,
    /// What starts the Conda helper.
    pub helper: MemSpawn,
    pub mirrors: Vec<Rule>,
    /// The environment in use; `None` is the default.
    pub environment: Option<EnvName>,
}

impl World {
    pub fn new(manifest: &str) -> Self {
        let world = Self {
            fs: Arc::new(MemFs::new()),
            spawn: MemSpawn::new(),
            helper: MemSpawn::new(),
            mirrors: Vec::new(),
            environment: None,
        };
        world.manifest(manifest);
        world
    }

    /// Replace `gripsack.toml`.
    pub fn manifest(&self, text: &str) {
        file(
            &self.fs,
            &format!("{WORKSPACE}/gripsack.toml"),
            text.as_bytes(),
            0o644,
        );
    }

    /// Replace `gripsack.lock`.
    pub fn write_lock(&self, text: &str) {
        file(
            &self.fs,
            &format!("{WORKSPACE}/gripsack.lock"),
            text.as_bytes(),
            0o644,
        );
    }

    /// The text of `gripsack.lock`, when there is one.
    pub fn lock(&self) -> Option<String> {
        let ws = dir(&self.fs, WORKSPACE);
        self.fs
            .read(&ws, &name("gripsack.lock"))
            .ok()
            .map(|bytes| String::from_utf8(bytes).unwrap())
    }

    pub fn workspace(&self) -> Workspace<MemDir> {
        Workspace {
            dir: dir(&self.fs, WORKSPACE),
            path: PathBuf::from(WORKSPACE),
            kind: Kind::Project,
        }
    }

    /// One `ensure` on this machine against `net`.
    pub fn ensure(
        &self,
        net: &MemNet,
        host: &Host,
        request: &Request,
        mode: Mode,
    ) -> Result<Outcome, Report> {
        let fs: &MemFs = &self.fs;
        let state = env::open_state(fs, Path::new(STATE)).unwrap();
        let caps = LockCaps {
            progress: Default::default(),
            fs,
            net,
            spawn: &self.spawn,
            helper: HelperProcess(&self.helper),
            spool: &MemSpool::new(),
            locks: &MemLocks::new(),
            host,
            network: &NetSettings::default(),
            state: &state,
            environment: self.environment.as_ref(),
            downloads: DownloadPolicy {
                mirrors: &self.mirrors,
                limits: FetchLimits::default(),
                time: Duration::from_secs(60),
            },
        };
        driver::ensure(
            &self.workspace(),
            Path::new(WORKSPACE),
            request,
            mode,
            &caps,
            &mut Sources::new(),
        )
        .map(|(outcome, _)| outcome)
    }

    /// `grip lock --check`: whether the lock answers the file. It is given
    /// the read half of the filesystem and nothing else.
    pub fn check(&self) -> Result<bool, Report> {
        let fs: &MemFs = &self.fs;
        driver::check(
            fs,
            &self.workspace(),
            Path::new(WORKSPACE),
            &mut Sources::new(),
        )
    }

    /// `grip lock` on a machine with glibc 2.39.
    pub fn lock_with(&self, net: &MemNet) -> Result<Outcome, Report> {
        self.ensure(net, &host(Some((2, 39))), &Request::Complete, Mode::Write)
    }

    /// The mode of `path` below the state directory's `store/`.
    pub fn stored(&self, path: &str) -> Option<u32> {
        let (parent, leaf) = path.rsplit_once('/')?;
        let mut current = dir(&self.fs, &format!("{STATE}/store"));
        for part in parent.split('/') {
            current = self.fs.open_dir(&current, &name(part)).ok()?;
        }
        let bits = self.fs.metadata(&current, &name(leaf)).ok()?;
        Some(bits.permissions.bits())
    }
}

/// The codes of a report, in order.
pub fn codes(report: &Report) -> Vec<Code> {
    report
        .diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.code)
        .collect()
}

/// One release as the API lists it: its tag, whether it is a pre-release,
/// and its assets as (name, number, bytes when the API reports a digest).
pub struct Listed<'a> {
    pub tag: &'a str,
    pub prerelease: bool,
    pub assets: &'a [(&'a str, u64, Option<&'a [u8]>)],
}

/// The body of a release list.
pub fn releases(listed: &[Listed<'_>]) -> String {
    let releases: Vec<String> = listed
        .iter()
        .map(|release| {
            let assets: Vec<String> = release
                .assets
                .iter()
                .map(|(name, id, body)| {
                    let digest = match body {
                        Some(body) => format!("\"sha256:{}\"", Sha256::of(body)),
                        None => String::from("null"),
                    };
                    format!(r#"{{"id": {id}, "name": "{name}", "digest": {digest}}}"#)
                })
                .collect();
            format!(
                r#"{{"tag_name": "{}", "draft": false, "prerelease": {}, "assets": [{}]}}"#,
                release.tag,
                release.prerelease,
                assets.join(", ")
            )
        })
        .collect();
    format!("[{}]", releases.join(", "))
}

/// The first page of the release list of `o/r` on github.com.
pub const RELEASES: &str = "https://api.github.com/repos/o/r/releases?per_page=100&page=1";

/// Where github.com serves the asset `name` of the release `tag` of `o/r`.
pub fn asset_url(tag: &str, name: &str) -> String {
    format!("https://github.com/o/r/releases/download/{tag}/{name}")
}

/// `bytes`, gzipped.
pub fn gz(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

/// What an ELF file built by [`elf`] is.
#[derive(Clone, Copy)]
pub struct Elf<'a> {
    /// `ET_DYN` and not `ET_EXEC`.
    pub shared: bool,
    /// `PT_INTERP`.
    pub loader: Option<&'a str>,
    /// `DT_NEEDED`, in order.
    pub needed: &'a [&'a str],
    /// The symbol versions needed of the first library, such as `GLIBC_2.34`.
    pub versions: &'a [&'a str],
    /// `DF_1_PIE`.
    pub pie: bool,
    /// `e_machine`: 62 is x86_64.
    pub machine: u16,
}

pub const GNU_LOADER: &str = "/lib64/ld-linux-x86-64.so.2";
pub const MUSL_LOADER: &str = "/lib/ld-musl-x86_64.so.1";

/// A statically linked program.
pub const STATIC: Elf<'static> = Elf {
    shared: false,
    loader: None,
    needed: &[],
    versions: &[],
    pie: false,
    machine: 62,
};

/// A program linked against glibc that needs the symbol versions `versions`.
pub fn gnu<'a>(versions: &'a [&'a str]) -> Elf<'a> {
    Elf {
        shared: true,
        loader: Some(GNU_LOADER),
        needed: &["libc.so.6"],
        versions,
        pie: true,
        machine: 62,
    }
}

/// The bytes of a 64-bit little-endian ELF file that is `what`. Every
/// address is the file offset: one `PT_LOAD` maps the whole file.
pub fn elf(what: Elf<'_>) -> Vec<u8> {
    const PHDR: usize = 56;
    let dynamic = !what.needed.is_empty() || what.pie || !what.versions.is_empty();
    let headers = 1 + usize::from(what.loader.is_some()) + usize::from(dynamic);
    let mut offset = 0x40 + headers * PHDR;

    let interp: Vec<u8> = what
        .loader
        .map(|loader| [loader.as_bytes(), b"\0"].concat())
        .unwrap_or_default();
    let interp_at = offset;
    offset += interp.len();

    // The string table: needed names, then version names.
    let mut strtab = vec![0u8];
    let mut put = |text: &str| -> u32 {
        let at = strtab.len() as u32;
        strtab.extend_from_slice(text.as_bytes());
        strtab.push(0);
        at
    };
    let needed: Vec<u32> = what.needed.iter().map(|name| put(name)).collect();
    let versions: Vec<u32> = what.versions.iter().map(|name| put(name)).collect();
    let strtab_at = offset;
    offset += strtab.len();

    // One Verneed record for the first library, then its Vernaux chain.
    let mut verneed = Vec::new();
    if !versions.is_empty() {
        verneed.extend_from_slice(&1u16.to_le_bytes());
        verneed.extend_from_slice(&(versions.len() as u16).to_le_bytes());
        verneed.extend_from_slice(&needed.first().copied().unwrap_or(0).to_le_bytes());
        verneed.extend_from_slice(&16u32.to_le_bytes());
        verneed.extend_from_slice(&0u32.to_le_bytes());
        for (index, name) in versions.iter().enumerate() {
            let last = index + 1 == versions.len();
            verneed.extend_from_slice(&0u32.to_le_bytes());
            verneed.extend_from_slice(&0u16.to_le_bytes());
            verneed.extend_from_slice(&(index as u16 + 2).to_le_bytes());
            verneed.extend_from_slice(&name.to_le_bytes());
            verneed.extend_from_slice(&(if last { 0u32 } else { 16 }).to_le_bytes());
        }
    }
    let verneed_at = offset;
    offset += verneed.len();

    let mut section = Vec::new();
    let mut entry = |tag: u64, value: u64| {
        section.extend_from_slice(&tag.to_le_bytes());
        section.extend_from_slice(&value.to_le_bytes());
    };
    if dynamic {
        for name in &needed {
            entry(1, u64::from(*name));
        }
        entry(5, strtab_at as u64);
        if !verneed.is_empty() {
            entry(0x6fff_fffe, verneed_at as u64);
            entry(0x6fff_ffff, 1);
        }
        if what.pie {
            entry(0x6fff_fffb, 0x0800_0000);
        }
        entry(0, 0);
    }
    let dynamic_at = offset;
    offset += section.len();
    let total = offset as u64;

    let mut bytes = vec![0u8; 0x40];
    bytes[0..4].copy_from_slice(b"\x7fELF");
    bytes[4] = 2;
    bytes[5] = 1;
    bytes[6] = 1;
    bytes[16..18].copy_from_slice(&(if what.shared { 3u16 } else { 2 }).to_le_bytes());
    bytes[18..20].copy_from_slice(&what.machine.to_le_bytes());
    bytes[0x18..0x20].copy_from_slice(&0x400u64.to_le_bytes());
    bytes[0x20..0x28].copy_from_slice(&0x40u64.to_le_bytes());
    bytes[0x36..0x38].copy_from_slice(&(PHDR as u16).to_le_bytes());
    bytes[0x38..0x3a].copy_from_slice(&(headers as u16).to_le_bytes());
    let mut header = |kind: u32, at: u64, size: u64| {
        bytes.extend_from_slice(&kind.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        for value in [at, at, at, size, size, 0] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    };
    header(1, 0, total);
    if what.loader.is_some() {
        header(3, interp_at as u64, interp.len() as u64);
    }
    if dynamic {
        header(2, dynamic_at as u64, section.len() as u64);
    }
    bytes.extend_from_slice(&interp);
    bytes.extend_from_slice(&strtab);
    bytes.extend_from_slice(&verneed);
    bytes.extend_from_slice(&section);
    bytes
}

/// One package a fake Conda helper knows: its record in a solve and the
/// bytes of its archive.
#[derive(Clone)]
pub struct Served {
    pub record: SolvedPackage,
    pub body: Vec<u8>,
}

impl Served {
    /// A package of the first channel asked, in `linux-64`, whose archive
    /// is `body`.
    pub fn new(name: &str, version: &str, file_name: &str, body: Vec<u8>) -> Self {
        Self {
            record: SolvedPackage {
                name: name.into(),
                version: version.to_owned().try_into().unwrap(),
                build: "h0_0".into(),
                subdir: "linux-64".into(),
                file_name: file_name.into(),
                sha256: Sha256::of(&body).to_string(),
                size: body.len() as u64,
                channel: 0,
            },
            body,
        }
    }
}

/// A Conda helper at [`HELPER`] that solves every request to `solve` and
/// downloads what it knows into the directory it is given on `fs`.
pub fn conda_helper(fs: &Arc<MemFs>, solve: Vec<Served>) -> MemSpawn {
    let fs = Arc::clone(fs);
    MemSpawn::new().program(HELPER, move |launch| {
        let response = match protocol::decode_request(&launch.input).unwrap() {
            CondaRequest::Solve(request) => Response::Solved(SolvedResponse {
                attempt: request.attempt,
                packages: solve.iter().map(|served| served.record.clone()).collect(),
            }),
            CondaRequest::Download(request) => {
                let into = dir(&fs, &request.directory);
                let mut files = Vec::new();
                for archive in &request.archives {
                    let Some(served) = solve.iter().find(|served| {
                        archive
                            .url
                            .ends_with(&format!("/{}", served.record.file_name))
                    }) else {
                        continue;
                    };
                    let mut file = fs
                        .create_file(&into, &name(&archive.sha256), Permissions::new(0o600))
                        .unwrap();
                    fs.write(&mut file, &served.body).unwrap();
                    files.push(DownloadedFile {
                        sha256: archive.sha256.clone(),
                        size: served.body.len() as u64,
                    });
                }
                Response::Downloaded(DownloadedResponse {
                    attempt: request.attempt,
                    files,
                })
            }
        };
        Status {
            stdout: protocol::encode_response(&response).unwrap(),
            ..Status::exited(0)
        }
    })
}
