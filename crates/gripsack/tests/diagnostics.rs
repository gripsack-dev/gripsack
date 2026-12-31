//! Spec: docs/spec/cli.md
//!
//! One fixture or more for every `Code` (`CLI-2`). A fixture is a directory
//! of `tests/fixtures/diagnostics/` named `CODE-what`: the files of a
//! workspace as the user wrote them, `args` (the command line; `check`
//! when the file is absent), and the two renderings of what `grip` then
//! reports, checked byte for byte: `expected.stderr`, the text of the
//! terminal, and `expected.json`, the object of `--json`.
//!
//! The command runs whole, from the clap types to the `Output`, over the
//! in-memory ports. What a file of the workspace cannot say (what the
//! network answers, the machine's glibc, the mode of the state directory) is
//! the fixture's scene in [`SCENES`]. A code that no command of this build
//! reports yet has its diagnostic written out in [`PLANNED`], so its
//! rendering is fixed before its reader lands.
//!
//! `BLESS=1 cargo test -p gripsack --test diagnostics` rewrites the expected
//! files; read the diff before committing it.

#[expect(
    dead_code,
    reason = "the engine's test machine: this crate uses a part"
)]
#[path = "../../gripsack-engine/tests/support/world.rs"]
mod world;

use clap::Parser;
use gripsack_cli::cli::Cli;
use gripsack_cli::commands::{self, Caps, Installation, StateLocks};
use gripsack_cli::output::{Output, Terminal};
use gripsack_cli::render;
use gripsack_engine::fetch::conda::helper::HelperProcess;
use gripsack_engine::fetch::conda::protocol::{self, ErrorResponse, Response};
use gripsack_engine::port::{
    Fs, FsRead, Host, MemClock, MemFs, MemLocks, MemNet, MemSpawn, MemSpool, Name, NetSettings,
    Permissions, Status,
};
use gripsack_manifest::diag::{Code, DeclarationCode, DeployCode, Diagnostic, Span};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use world::{STATE, WORKSPACE};

/// What a fixture's files cannot say.
struct Scene {
    /// Shared with a fake Conda helper, which writes what it downloads.
    fs: Arc<MemFs>,
    net: MemNet,
    root: bool,
    /// The glibc of the machine.
    glibc: Option<(u32, u32)>,
    /// The fixture's directory, for the bodies the network serves.
    fixture: PathBuf,
    /// What starts the Conda helper.
    helper: MemSpawn,
}

impl Scene {
    /// Serve `body` at `url`.
    fn serve(&mut self, url: &str, body: impl Into<Vec<u8>>) {
        self.net = std::mem::take(&mut self.net).serve(url, body);
    }

    /// Serve the fixture's file `name` at `url`.
    fn serve_file(&mut self, url: &str, name: &str) {
        let body = std::fs::read(self.fixture.join(name)).unwrap();
        self.serve(url, body);
    }
}

/// A tar archive of one file.
fn tar_of(path: &str, bytes: &[u8]) -> tar::Builder<Vec<u8>> {
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(bytes.len() as u64);
    header.set_mode(0o755);
    builder.append_data(&mut header, path, bytes).unwrap();
    builder
}

const TOOL_URL: &str = "https://example.org/dl/tool";
/// The Conda archive of the `W0308` fixture.
const GDB: &str = "gdb-15.1-h0_0.tar.bz2";
const ARCHIVE_URL: &str = "https://example.org/dl/tool.tar";

/// Sets a scene.
type Set = fn(&mut Scene);

/// The scene of each fixture that has one, by the fixture's name.
const SCENES: &[(&str, Set)] = &[
    ("W0515-root-apply", |scene| {
        scene.root = true;
        home_workspace(scene);
    }),
    ("E0126-files-source", home_workspace),
    ("E0133-hook-cycle", home_workspace),
    ("E0134-project-only-key", home_workspace),
    ("E0516-external-target", home_workspace),
    ("E0707-adopt-refused", |scene| {
        home_workspace(scene);
        world::file(&scene.fs, "/home/u/.netrc", b"secret\n", 0o600);
    }),
    ("E0708-adopt-conflict", |scene| {
        home_workspace(scene);
        world::file(&scene.fs, "/home/u/.bashrc", b"# live\n", 0o644);
    }),
    ("E0709-release-refused", home_workspace),
    ("E0211-ambiguous-asset", |scene| {
        scene.serve_file(world::RELEASES, "releases.json");
    }),
    ("E0212-no-asset", |scene| {
        scene.serve_file(world::RELEASES, "releases.json");
    }),
    ("E0213-asset-not-matched", |scene| {
        scene.serve_file(world::RELEASES, "releases.json");
    }),
    ("E0222-no-release", |scene| {
        scene.serve_file(world::RELEASES, "releases.json");
    }),
    // A program linked against musl, locked on a machine that has glibc.
    ("E0223-asset-cannot-run", |scene| {
        let musl = world::Elf {
            loader: Some(world::MUSL_LOADER),
            needed: &["libc.musl-x86_64.so.1"],
            ..world::gnu(&[])
        };
        scene.serve(TOOL_URL, world::elf(musl));
    }),
    // A program that needs glibc 2.38, for a file that states 2.28.
    ("E0224-glibc-too-new", |scene| {
        scene.serve(TOOL_URL, world::elf(world::gnu(&["GLIBC_2.38"])));
    }),
    // The host serves other bytes than the lock names.
    ("E0301-download-digest", |scene| {
        scene.serve(TOOL_URL, "#!/bin/sh\necho changed\n");
    }),
    // The bytes the lock names, which are not the tree it names.
    ("E0302-tree-digest", |scene| {
        scene.serve(TOOL_URL, "#!/bin/sh\necho tool 1.0\n");
    }),
    // A link that leaves the archive's root.
    ("E0303-unsafe-archive", |scene| {
        let mut builder = tar_of("tool/bin/tool", b"#!/bin/sh\n");
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        builder
            .append_link(&mut header, "tool/out", "../../etc/passwd")
            .unwrap();
        scene.serve(ARCHIVE_URL, builder.into_inner().unwrap());
    }),
    // One entry more than an archive may have.
    ("E0304-archive-limit", |scene| {
        let mut builder = tar::Builder::new(Vec::new());
        for index in 0..=100_000 {
            let mut header = tar::Header::new_gnu();
            header.set_size(0);
            header.set_mode(0o644);
            builder
                .append_data(&mut header, format!("tool/{index}"), std::io::empty())
                .unwrap();
        }
        scene.serve(ARCHIVE_URL, builder.into_inner().unwrap());
    }),
    ("E0305-apply-github-auth", |scene| {
        home_workspace(scene);
        scene.net = MemNet::new()
            .gh_host(gripsack_engine::port::TokenHost::Named(
                "ghe.corp.example".into(),
            ))
            .status(
                "https://ghe.corp.example/api/v3/repos/acme/corp/releases/assets/54791",
                401,
            );
    }),
    // The machine's mirror serves other bytes than the lock names.
    ("E0301-through-a-mirror", |scene| {
        machine_mirror(scene);
        scene.serve(MIRRORED_TOOL_URL, "#!/bin/sh\necho changed\n");
    }),
    // The machine's mirror serves the bytes the lock names, which are not
    // the tree it names.
    ("E0302-through-a-mirror", |scene| {
        machine_mirror(scene);
        scene.serve(MIRRORED_TOOL_URL, "#!/bin/sh\necho tool 1.0\n");
    }),
    // E0305: the host has nothing at the URL, which needs no scene.
    // Locking behind a mirror that has nothing at the URL: upstream is not
    // asked.
    ("E0305-through-a-mirror", |scene| {
        machine_mirror(scene);
        scene.serve(TOOL_URL, "#!/bin/sh\necho tool\n");
    }),
    // A zip whose one entry is compressed with LZMA.
    ("E0306-unsupported-archive", |scene| {
        scene.serve_file("https://example.org/dl/tool.zip", "tool.zip");
    }),
    // The helper refuses the solve.
    ("E0307-conda-helper", |scene| {
        scene.helper = MemSpawn::new().program(world::HELPER, |launch| {
            let request = protocol::decode_request(&launch.input).unwrap();
            let refusal = Response::Error(ErrorResponse {
                attempt: Some(request.attempt()),
                message:
                    "cannot solve the request: nothing provides python 3.13 needed by the request"
                        .into(),
            });
            Status {
                stdout: protocol::encode_response(&refusal).unwrap(),
                ..Status::exited(1)
            }
        });
    }),
    // A package of the solve has an activation script and a post-link
    // script: the archive is the fixture's.
    ("W0308-conda-scripts", |scene| {
        let body = std::fs::read(scene.fixture.join(GDB)).unwrap();
        let gdb = world::Served::new("gdb", "15.1", GDB, body);
        scene.helper = world::conda_helper(&scene.fs, vec![gdb]);
    }),
    ("E0401-host-cannot-run", |scene| scene.glibc = Some((2, 17))),
    // A file of the user's where the workspace has `home/.bashrc`.
    ("E0501-foreign-object", |scene| {
        home_workspace(scene);
        world::file(&scene.fs, "/home/u/.bashrc", b"# mine\n", 0o644);
    }),
    // The workspace's `home/.bashrc`, byte for byte, but private: only the
    // bits differ, and the message says so.
    ("E0501-only-bits", |scene| {
        home_workspace(scene);
        let bytes = std::fs::read(scene.fixture.join("home/.bashrc")).unwrap();
        world::file(&scene.fs, "/home/u/.bashrc", &bytes, 0o600);
    }),
    ("E0503-no-earlier-generation", home_workspace),
    ("E0503-no-such-generation", home_workspace),
    // A directory where the workspace has `home/.config/app.toml`.
    ("E0506-not-a-file", |scene| {
        home_workspace(scene);
        world::dir(&scene.fs, "/home/u/.config/app.toml");
    }),
    // A state directory an earlier grip wrote: no `format`, and a file.
    ("E0502-state-predates", |scene| {
        world::file(&scene.fs, &format!("{STATE}/version"), b"0.63.0\n", 0o600);
    }),
    ("E0514-damaged-state", |scene| {
        world::dir(&scene.fs, &format!("{STATE}/store"));
    }),
    // Generation 1 took over a file at `~/.config/plugin`, and the new
    // manifest asks for `~/.config/plugin/child`: the file would return there.
    ("E0518-in-the-way", |scene| {
        home_workspace(scene);
        gripsack_engine::env::open_state(&*scene.fs, Path::new(STATE)).unwrap();
        let manifest = format!(
            r#"{{"format": 1, "env": null, "slots": [{{"destination": "~/.config/plugin", "mode": "copy", "object": "{}", "exec": false, "private": false, "displaced": {{"object": "{}", "perm": 420}}}}]}}"#,
            "a".repeat(64),
            "b".repeat(64)
        );
        world::file(&scene.fs, &format!("{STATE}/format"), b"2\n", 0o600);
        world::file(
            &scene.fs,
            &format!("{STATE}/generations/1/manifest"),
            manifest.as_bytes(),
            0o600,
        );
        scene
            .fs
            .symlink(
                &world::dir(&scene.fs, STATE),
                &Name::new("current").unwrap(),
                Path::new("generations/1"),
            )
            .unwrap();
    }),
    ("E0501-foreign-keys", |scene| {
        home_workspace(scene);
        let settings = b"{\"theme\": \"light\", \"size\": 12}\n";
        world::file(&scene.fs, "/home/u/.app.json", settings, 0o644);
    }),
    ("E0519-not-a-document", |scene| {
        home_workspace(scene);
        let cut = b"{\n  \"theme\": \"light\"\n  \"size\": 12\n}\n";
        world::file(&scene.fs, "/home/u/.app.json", cut, 0o644);
    }),
    // An object of the store whose file was changed after it was sealed.
    ("E0601-corrupt-object", |scene| {
        let state = gripsack_engine::env::open_state(&*scene.fs, Path::new(STATE)).unwrap();
        let object = gripsack_engine::store::object::put_file(
            &Name::new("tool").unwrap(),
            b"#!/bin/sh\necho tool\n",
            Permissions::new(0o755),
            gripsack_engine::store::Area::Shared,
            state.home(),
            &*scene.fs,
        )
        .unwrap();
        let path = format!("{STATE}/store/{object}");
        let dir = world::dir(&scene.fs, &path);
        scene
            .fs
            .set_dir_mode(&dir, Permissions::new(0o755))
            .unwrap();
        world::file(
            &scene.fs,
            &format!("{path}/tool"),
            b"#!/bin/sh\necho changed\n",
            0o555,
        );
    }),
    // The current generation's directory has no manifest.
    ("E0602-unreadable-manifest", |scene| {
        gripsack_engine::env::open_state(&*scene.fs, Path::new(STATE)).unwrap();
        world::dir(&scene.fs, &format!("{STATE}/generations/1"));
        scene
            .fs
            .symlink(
                &world::dir(&scene.fs, STATE),
                &Name::new("current").unwrap(),
                Path::new("generations/1"),
            )
            .unwrap();
    }),
    // A root of an environment that is not a root file.
    ("E0603-unreadable-root", |scene| {
        gripsack_engine::env::open_state(&*scene.fs, Path::new(STATE)).unwrap();
        world::file(
            &scene.fs,
            &format!("{STATE}/roots/environments/work"),
            b"the tools of work\n",
            0o600,
        );
    }),
    // Generation 1 deployed `~/.bashrc` as a copy, whose object is under
    // `private/`; it is gone, and `grip rollback 1` is asked.
    ("E0508-missing-object", |scene| {
        home_workspace(scene);
        gripsack_engine::env::open_state(&*scene.fs, Path::new(STATE)).unwrap();
        let copy = format!(
            r#"{{"format": 1, "env": null, "slots": [{{"destination": "~/.bashrc", "mode": "copy", "object": "{}", "exec": false, "private": false}}]}}"#,
            "5f2b".repeat(16)
        );
        for (number, manifest) in [
            (1, copy.as_str()),
            (2, r#"{"format": 1, "env": null, "slots": []}"#),
        ] {
            world::file(
                &scene.fs,
                &format!("{STATE}/generations/{number}/manifest"),
                manifest.as_bytes(),
                0o600,
            );
        }
        scene
            .fs
            .symlink(
                &world::dir(&scene.fs, STATE),
                &Name::new("current").unwrap(),
                Path::new("generations/2"),
            )
            .unwrap();
    }),
    // The current generation links `~/.local/bin/clangd` to a path that
    // is not there (#613): an advisory, and the only thing doctor says.
    ("W0517-dangling-target", |scene| {
        home_workspace(scene);
        gripsack_engine::env::open_state(&*scene.fs, Path::new(STATE)).unwrap();
        let target = "/opt/corp/bin/clangd";
        let descriptor = gripsack_engine::deploy::stage::external_descriptor(target);
        for (leaf, bytes) in [
            ("kind", &b"external-link-v1"[..]),
            ("target", target.as_bytes()),
        ] {
            world::file(
                &scene.fs,
                &format!("{STATE}/store/{descriptor}/{leaf}"),
                bytes,
                0o444,
            );
        }
        let manifest = format!(
            r#"{{"format": 1, "env": null, "slots": [{{"destination": "~/.local/bin/clangd", "mode": "link", "object": "{descriptor}", "exec": false, "private": false, "source": "{STATE}/store/{descriptor}", "external_target": "{target}"}}]}}"#
        );
        world::file(
            &scene.fs,
            &format!("{STATE}/generations/1/manifest"),
            manifest.as_bytes(),
            0o600,
        );
        scene
            .fs
            .symlink(
                &world::dir(&scene.fs, STATE),
                &Name::new("current").unwrap(),
                Path::new("generations/1"),
            )
            .unwrap();
    }),
    // `private/` gives group a bit: it keeps displaced files.
    ("E0509-private-directory", |scene| {
        gripsack_engine::env::open_state(&*scene.fs, Path::new(STATE)).unwrap();
        let private = world::dir(&scene.fs, &format!("{STATE}/private"));
        scene
            .fs
            .set_dir_mode(&private, Permissions::new(0o750))
            .unwrap();
    }),
    // Group and others can write the state directory.
    ("E0509-state-directory", |scene| {
        let root = scene.fs.root().unwrap();
        let name = Name::new(STATE.trim_start_matches('/')).unwrap();
        scene
            .fs
            .create_dir(&root, &name, Permissions::new(0o777))
            .unwrap();
    }),
    // Generation numbers are exhausted: `generations/high-water` is already u64::MAX.
    ("E0901-internal-invariant", |scene| {
        home_workspace(scene);
        gripsack_engine::env::open_state(&*scene.fs, Path::new(STATE)).unwrap();
        world::file(
            &scene.fs,
            &format!("{STATE}/generations/high-water"),
            format!("{}\n", u64::MAX).as_bytes(),
            0o600,
        );
    }),
];

/// Where the machine's mirror serves [`TOOL_URL`].
const MIRRORED_TOOL_URL: &str = "https://mirror.corp.example/org/dl/tool";

/// A machine whose current generation routes `https://example.org/`
/// through a mirror (docs/spec/store.md, "Download mirrors"): the
/// generation's manifest, as `apply` writes it, and `current`.
fn machine_mirror(scene: &mut Scene) {
    gripsack_engine::env::open_state(&*scene.fs, Path::new(STATE)).unwrap();
    let manifest = r#"{"format": 1, "env": null, "mirrors": [["https://example.org/", "https://mirror.corp.example/org/"]], "slots": []}"#;
    world::file(
        &scene.fs,
        &format!("{STATE}/generations/1/manifest"),
        manifest.as_bytes(),
        0o600,
    );
    scene
        .fs
        .symlink(
            &world::dir(&scene.fs, STATE),
            &Name::new("current").unwrap(),
            Path::new("generations/1"),
        )
        .unwrap();
}

/// The fixture's workspace as the home workspace: `~/.config/gripsack` links
/// to it, as `grip init --home` makes it.
fn home_workspace(scene: &mut Scene) {
    let config = world::dir(&scene.fs, "/home/u/.config");
    scene
        .fs
        .symlink(
            &config,
            &Name::new("gripsack").unwrap(),
            Path::new(WORKSPACE),
        )
        .unwrap();
}

/// A diagnostic no command of this build reports yet, pointing at `at` in
/// the fixture's `gripsack.toml`.
struct Planned {
    fixture: &'static str,
    /// The issue that brings the code's reader: the fixture then runs it.
    issue: &'static str,
    at: &'static str,
    diagnostic: fn(Option<Span>) -> Diagnostic,
}

/// The codes of the home plan's reader (docs/spec/deploy.md,
/// docs/spec/machines.md), `E0125`, `E0128` and `W0131`, and the
/// deployment codes a fixture over the in-memory ports cannot reach yet:
/// a hook that runs, a second filesystem, an interrupted convergence.
const PLANNED: &[Planned] = &[
    Planned {
        fixture: "E0125-hook-interpreter",
        issue: "#538",
        at: "\"hooks/fonts.sh\"",
        diagnostic: |span| {
            located(
                Diagnostic::new(
                    Code::Declaration(DeclarationCode::HookInterpreter),
                    "the first line of `hooks/fonts.sh` names no interpreter: `#!/usr/bin/env fc-cache` is not a command or a tool of the environment `default`",
                ),
                span,
            )
            .help("write `#!/bin/sh`, another absolute path, or `#!/usr/bin/env NAME` with a tool of the environment")
        },
    },
    Planned {
        fixture: "E0128-hidden-home-file",
        issue: "#478",
        at: "\"~/.gitconfig\"",
        diagnostic: |span| {
            located(
                Diagnostic::new(
                    Code::Declaration(DeclarationCode::HiddenHomeFile),
                    "`home/.gitconfig` is hidden by the `[files]` entry `~/.gitconfig`",
                ),
                span,
            )
            .help("remove `home/.gitconfig`, or the entry")
        },
    },
    Planned {
        fixture: "E0504-malformed-block",
        issue: "#481",
        at: "",
        diagnostic: |_| {
            Diagnostic::new(
                Code::Deploy(DeployCode::MalformedBlock),
                "the Gripsack block of `~/.profile` is malformed: its markers cannot be placed",
            )
            .help("repair or remove the markers of the managed block, then apply again")
        },
    },
    Planned {
        fixture: "E0505-hook-failed",
        issue: "#481",
        at: "",
        diagnostic: |_| {
            Diagnostic::new(
                Code::Deploy(DeployCode::HookFailed),
                "the hook `fonts` failed: it exited with 1",
            )
            .help("the generation stands; the hook runs again at the next `grip apply`")
        },
    },
    Planned {
        fixture: "E0507-destination-inside",
        issue: "#481",
        at: "",
        diagnostic: |_| {
            Diagnostic::new(
                Code::Deploy(DeployCode::DestinationInside),
                "the directory of `~/.config/gripsack/x` is inside the workspace or the state directory",
            )
            .help("a destination cannot be in the workspace or the state directory: change the entry")
        },
    },
    Planned {
        fixture: "W0510-kept-unexpected",
        issue: "#481",
        at: "",
        diagnostic: |_| {
            Diagnostic::new(
                Code::Deploy(DeployCode::KeptUnexpected),
                "`~/.bashrc` held something gripsack did not expect; it is kept at `/state/private/5f2b/.bashrc`",
            )
            .help("copy it back from there if you want it; `grip status` lists what is kept")
        },
    },
    Planned {
        fixture: "W0511-no-atomic-exchange",
        issue: "#416",
        at: "",
        diagnostic: |_| {
            Diagnostic::new(
                Code::Deploy(DeployCode::NoAtomicExchange),
                "`/mnt/c/app.ini` is on a filesystem without atomic exchange: it was checked, then replaced",
            )
            .help("an edit made between the two steps is kept and reported")
        },
    },
    Planned {
        fixture: "W0512-kept-displaced",
        issue: "#481",
        at: "",
        diagnostic: |_| {
            Diagnostic::new(
                Code::Deploy(DeployCode::KeptDisplaced),
                "what `~/.gitconfig` held before gripsack could not be put back; it is kept at `/state/private/5f2b/.gitconfig`",
            )
            .help("copy it back from there if you want it; `grip status` lists what is kept")
        },
    },
    Planned {
        fixture: "E0513-no-interpreter",
        issue: "#538",
        at: "",
        diagnostic: |_| {
            Diagnostic::new(
                Code::Deploy(DeployCode::NoInterpreter),
                "hook `fonts` runs `/usr/bin/python3`, and this machine has no executable file there",
            )
            .help("install the interpreter, or change the first line of the hook")
        },
    },
    Planned {
        fixture: "W0131-unmatched-home-directory",
        issue: "#478",
        at: "",
        diagnostic: |_| {
            Diagnostic::new(
                Code::Declaration(DeclarationCode::UnmatchedHomeDirectory),
                "`home.laptop/` matches no environment of the file",
            )
            .help("add `[environments.laptop]`, or rename the directory after an environment")
        },
    },
];

fn located(diagnostic: Diagnostic, span: Option<Span>) -> Diagnostic {
    match span {
        Some(span) => diagnostic.at(span),
        None => diagnostic,
    }
}

/// Every file below `from`, relative to it.
fn files(from: &Path, below: &Path, found: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(from.join(below))
        .unwrap()
        .map(|entry| entry.unwrap())
        .collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = below.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            files(from, &path, found);
        } else {
            found.push(path);
        }
    }
}

/// What the fixture's directory holds beside the workspace.
const NOT_OF_THE_WORKSPACE: &[&str] = &[
    "args",
    "expected.stderr",
    "expected.json",
    "releases.json",
    "tool.zip",
    GDB,
];

/// The text of the terminal and the object of `--json` for one fixture, and
/// the codes it reported.
fn run(fixture: &Path) -> (String, String, Vec<Code>) {
    let name = fixture.file_name().unwrap().to_str().unwrap();
    let mut scene = Scene {
        fs: Arc::new(MemFs::new()),
        net: MemNet::new(),
        glibc: Some((2, 39)),
        root: false,
        fixture: fixture.to_path_buf(),
        helper: MemSpawn::new(),
    };
    world::dir(&scene.fs, WORKSPACE);
    let mut found = Vec::new();
    files(fixture, Path::new(""), &mut found);
    for path in found {
        let relative = path.to_str().unwrap();
        if NOT_OF_THE_WORKSPACE.contains(&relative) {
            continue;
        }
        let bytes = std::fs::read(fixture.join(&path)).unwrap();
        let mode = if relative.contains("/bin/") {
            0o755
        } else {
            0o644
        };
        world::file(&scene.fs, &format!("{WORKSPACE}/{relative}"), &bytes, mode);
    }
    if let Some((_, set)) = SCENES.iter().find(|(scene, _)| *scene == name) {
        set(&mut scene);
    }

    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let mut out = Output::new(&mut stdout, &mut stderr, Terminal::default());
    if let Some(planned) = PLANNED.iter().find(|planned| planned.fixture == name) {
        assert!(planned.issue.starts_with('#'));
        let text = std::fs::read_to_string(fixture.join("gripsack.toml")).unwrap();
        let file = out.sources().add("gripsack.toml", text.clone());
        let span = text
            .find(planned.at)
            .filter(|_| !planned.at.is_empty())
            .map(|start| Span::new(file, start..start + planned.at.len()));
        out.diagnostics(&[(planned.diagnostic)(span)]);
    } else {
        let args = std::fs::read_to_string(fixture.join("args")).unwrap_or_else(|_| "check".into());
        let cli = Cli::try_parse_from(std::iter::once("grip").chain(args.split_whitespace()))
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        let mut host: Host = world::host(scene.glibc);
        host.running_as_root = scene.root;
        let (locks, roots) = (MemLocks::new(), MemLocks::new());
        let caps = Caps {
            fs: &*scene.fs,
            host: &host,
            cwd: Path::new(WORKSPACE),
            net: &scene.net,
            network: &NetSettings::default(),
            spool: &MemSpool::new(),
            spawn: &MemSpawn::new(),
            helper: HelperProcess(&scene.helper),
            state: Some(StateLocks {
                locks: &locks,
                roots: &roots,
            }),
            clock: &MemClock::new(),
        };
        // No fixture runs `self-update`, which has no diagnostic.
        let installation = Installation {
            locks: &MemLocks::new(),
            exe: None,
            probe: &MemSpawn::new(),
        };
        let status = commands::status(cli, &caps, &installation, &mut out);
        let failed = out
            .reported()
            .iter()
            .any(|diagnostic| diagnostic.code.to_string().starts_with('E'));
        assert_eq!(
            status,
            if failed { 2 } else { 0 },
            "{name}: the exit status"
        );
    }
    let codes = out
        .reported()
        .iter()
        .map(|diagnostic| diagnostic.code)
        .collect();
    let mut json = render::json(out.reported(), out.registered());
    json.push('\n');
    drop(out);
    assert_eq!(stdout, b"", "{name}: nothing is a result");
    (String::from_utf8(stderr).unwrap(), json, codes)
}

// claim: LOCK-15
// claim: CLI-2
#[test]
fn every_code() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/diagnostics");
    let mut fixtures: Vec<PathBuf> = std::fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    fixtures.sort();
    let bless = std::env::var_os("BLESS").is_some();
    let mut covered = BTreeSet::new();
    let mut wrong = Vec::new();
    for fixture in &fixtures {
        let name = fixture.file_name().unwrap().to_str().unwrap();
        let (text, json, codes) = run(fixture);
        let Some(code) = codes
            .iter()
            .copied()
            .find(|code| name.starts_with(&format!("{code}-")))
        else {
            wrong.push(format!(
                "{name} does not report the code it is named after:\n{text}"
            ));
            continue;
        };
        if let Some(other) = codes.iter().find(|other| **other != code) {
            wrong.push(format!("{name} reports {other} as well:\n{text}"));
        }
        covered.insert(code);
        for (file, rendered) in [("expected.stderr", &text), ("expected.json", &json)] {
            let expected = fixture.join(file);
            if bless {
                std::fs::write(&expected, rendered).unwrap();
            } else if std::fs::read_to_string(&expected).ok().as_ref() != Some(rendered) {
                wrong.push(format!(
                    "{name}/{file} is not what is rendered:\n{rendered}"
                ));
            }
        }
        // Text and JSON come from one structure: each code is in both.
        assert_eq!(
            text.matches(&format!("[{code}]: ")).count(),
            json.matches(&format!("\"code\":\"{code}\"")).count(),
            "{name}"
        );
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let all: BTreeSet<Code> = Code::ALL.iter().copied().collect();
    let missing: Vec<String> = all.difference(&covered).map(Code::to_string).collect();
    assert!(
        missing.is_empty(),
        "codes without a fixture under {}: {}",
        root.display(),
        missing.join(", ")
    );
    for (scene, _) in SCENES {
        assert!(
            root.join(scene).is_dir(),
            "a scene without a fixture: {scene}"
        );
    }
    for planned in PLANNED {
        assert!(root.join(planned.fixture).is_dir(), "{}", planned.fixture);
    }
}

/// `Code::ALL` is every variant: a code that is added to the enum and not to
/// the list would have no fixture and nobody would know.
#[test]
fn the_list_of_codes_is_the_enum() {
    let mut numbers: Vec<u16> = Code::ALL.iter().map(|code| code.number()).collect();
    let listed = numbers.len();
    numbers.dedup();
    assert_eq!(numbers.len(), listed, "a code is listed twice");
    assert!(numbers.is_sorted(), "the codes are in number order");
    // Every enum of the file but `Code` itself, whose variants are the areas.
    let source = include_str!("../../gripsack-manifest/src/diag/code.rs");
    let variants: usize = source
        .split("\npub enum ")
        .skip(1)
        .map(|rest| rest.split_once("\n}").unwrap().0)
        .map(|body| {
            let numbered =
                |line: &&str| line.contains(" = ") && !line.trim_start().starts_with("//");
            body.lines().filter(numbered).count()
        })
        .sum();
    assert_eq!(variants, listed, "`Code::ALL` lists every numbered variant");
}
