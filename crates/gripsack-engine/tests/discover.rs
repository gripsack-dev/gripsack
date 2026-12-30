//! Spec: docs/spec/cli.md
//!
//! Workspace discovery and `init` over the in-memory filesystem: the nearest
//! `gripsack.toml` from any depth, the home workspace when there is none or
//! with `--home`, and never a project for a home command (`CLI-5`).

use gripsack_engine::port::{Fs, FsRead, Host, MemDir, MemFs, Name, ObjectKind, Permissions};
use gripsack_engine::workspace::{
    self, Choice, Initialized, Kind, STARTER, Scope, Seen, choose, discover, init,
};
use gripsack_manifest::diag::{Code, Sources, WorkspaceCode};
use std::path::{Path, PathBuf};

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// The directory at `path`, every missing one created on the way.
fn dir(fs: &MemFs, path: &str) -> MemDir {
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

fn file(fs: &MemFs, path: &str, bytes: &[u8]) {
    let (parent, leaf) = path.rsplit_once('/').unwrap();
    let parent = dir(fs, parent);
    let mut file = fs
        .create_file(&parent, &name(leaf), Permissions::new(0o644))
        .unwrap();
    fs.write(&mut file, bytes).unwrap();
}

fn link(fs: &MemFs, path: &str, target: &str) {
    let (parent, leaf) = path.rsplit_once('/').unwrap();
    fs.symlink(&dir(fs, parent), &name(leaf), Path::new(target))
        .unwrap();
}

fn host(variables: &[(&str, &str)]) -> Host {
    Host::new(
        variables
            .iter()
            .map(|(name, value)| (name.into(), value.into())),
        None,
        [],
    )
}

/// A machine: a home workspace that is a link to a dotfiles repository, two
/// projects, one inside the other, and directories with no file above them.
fn machine() -> MemFs {
    let fs = MemFs::new();
    file(&fs, "/home/u/dotfiles/gripsack.toml", b"# home\n");
    dir(&fs, "/home/u/dotfiles/home/.config/nvim");
    link(&fs, "/home/u/.config/gripsack", "../dotfiles");
    file(&fs, "/home/u/work/app/gripsack.toml", b"# app\n");
    dir(&fs, "/home/u/work/app/src/deep/er");
    file(&fs, "/home/u/work/app/vendor/lib/gripsack.toml", b"# lib\n");
    dir(&fs, "/home/u/work/app/vendor/lib/src");
    dir(&fs, "/home/u/work/notes");
    dir(&fs, "/srv/data");
    link(&fs, "/home/u/app", "work/app");
    link(&fs, "/srv/loop", "loop");
    // A directory of that name is not a workspace.
    dir(&fs, "/srv/odd/gripsack.toml");
    fs
}

const HOME: &[(&str, &str)] = &[("HOME", "/home/u")];

/// Where a command starts, which workspace it may use, and the workspace it
/// gets with its kind; `None` when there is none.
type Row = (&'static str, Scope, Option<(&'static str, Kind)>);

// claim: CLI-8
// #547: `/home` at `0711`, or a state directory of another user: every
// directory above a workspace is passed through by name and none is listed.
// To the one user of a `MemFs` a directory that others may only search is
// `0311`.
#[test]
fn a_workspace_below_a_directory_that_cannot_be_listed_is_found() {
    let fs = machine();
    let closed = |path: &str| {
        let (parent, leaf) = path.rsplit_once('/').unwrap();
        let parent = if parent.is_empty() { "/" } else { parent };
        let handle = fs.open_dir(&dir(&fs, parent), &name(leaf)).unwrap();
        fs.set_dir_mode(&handle, Permissions::new(0o311)).unwrap();
        assert_eq!(
            fs.read_dir(&handle).unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
    };
    // Above the project, above the home workspace, and the link's parent.
    for path in ["/home", "/home/u/work", "/home/u/.config"] {
        closed(path);
    }
    let found = |start: &str, scope| {
        let found = discover(&fs, &host(HOME), Path::new(start), scope).unwrap();
        (found.path, found.kind)
    };
    let app = PathBuf::from("/home/u/work/app");
    let dotfiles = PathBuf::from("/home/u/dotfiles");
    assert_eq!(
        found("/home/u/work/app/src/deep/er", Scope::ProjectOrHome),
        (app.clone(), Kind::Project)
    );
    assert_eq!(
        found("/home/u/app/src", Scope::ProjectOrHome),
        (app, Kind::Project)
    );
    assert_eq!(
        found("/home/u/work/notes", Scope::ProjectOrHome),
        (dotfiles.clone(), Kind::Home)
    );
    assert_eq!(
        found("/home/u/work/app", Scope::Home),
        (dotfiles, Kind::Home)
    );
    // The files of the workspace are read as before.
    let workspace = discover(
        &fs,
        &host(HOME),
        Path::new("/home/u/work/app/src"),
        Scope::ProjectOrHome,
    )
    .unwrap();
    assert_eq!(
        fs.read(&workspace.dir, &name("gripsack.toml")).unwrap(),
        b"# app\n"
    );
}

// claim: CLI-5
#[test]
fn table() {
    use Kind::{Home, Project};
    use Scope::ProjectOrHome as Any;
    let fs = machine();
    let dotfiles = "/home/u/dotfiles";
    let app = "/home/u/work/app";
    let lib = "/home/u/work/app/vendor/lib";
    #[rustfmt::skip]
    let rows: &[Row] = &[
        // The nearest file, from any depth.
        (app,                               Any, Some((app, Project))),
        ("/home/u/work/app/src",            Any, Some((app, Project))),
        ("/home/u/work/app/src/deep/er",    Any, Some((app, Project))),
        ("/home/u/work/app/vendor",         Any, Some((app, Project))),
        (lib,                               Any, Some((lib, Project))),
        ("/home/u/work/app/vendor/lib/src", Any, Some((lib, Project))),
        // However the directory is spelled.
        ("/home/u/app/src",                 Any, Some((app, Project))),
        ("/home/u/work/app/src/../vendor/./lib/src", Any, Some((lib, Project))),
        ("/home/u/work/notes/../../../u/work/app", Any, Some((app, Project))),
        // No project at or above: the home workspace.
        ("/home/u/work/notes",              Any, Some((dotfiles, Home))),
        ("/home/u",                         Any, Some((dotfiles, Home))),
        ("/srv/data",                       Any, Some((dotfiles, Home))),
        ("/srv/odd",                        Any, Some((dotfiles, Home))),
        ("/",                               Any, Some((dotfiles, Home))),
        // Inside the home workspace, by either spelling, it is the home
        // workspace and not a project.
        (dotfiles,                          Any, Some((dotfiles, Home))),
        ("/home/u/dotfiles/home/.config/nvim", Any, Some((dotfiles, Home))),
        ("/home/u/.config/gripsack/home",   Any, Some((dotfiles, Home))),
        // A home command, and any command with `--home`, never uses a
        // project, wherever it starts; the start need not even exist.
        (app,                               Scope::Home, Some((dotfiles, Home))),
        ("/home/u/work/app/src/deep/er",    Scope::Home, Some((dotfiles, Home))),
        (lib,                               Scope::Home, Some((dotfiles, Home))),
        ("/srv/data",                       Scope::Home, Some((dotfiles, Home))),
        ("/no/such/place",                  Scope::Home, Some((dotfiles, Home))),
        // A start that is not a directory is an error, not the home workspace.
        ("/no/such/place",                  Any, None),
        ("/home/u/work/app/gripsack.toml",  Any, None),
        ("/srv/loop",                       Any, None),
        ("relative/path",                   Any, None),
    ];
    for (start, scope, want) in rows {
        let found = discover(&fs, &host(HOME), Path::new(start), *scope);
        match (found, want) {
            (Ok(workspace), Some((path, kind))) => {
                assert_eq!(workspace.path, Path::new(path), "from {start} as {scope:?}");
                assert_eq!(workspace.kind, *kind, "from {start} as {scope:?}");
                // The handle is that directory: its file is the one there.
                let text = fs.read(&workspace.dir, &name("gripsack.toml")).unwrap();
                let label = path.rsplit('/').next().unwrap();
                let expected = if *kind == Home { "home" } else { label };
                assert_eq!(text, format!("# {expected}\n").as_bytes());
            }
            (Err(report), None) => {
                let diagnostic = &report.diagnostics()[0];
                assert_eq!(diagnostic.code, Code::Workspace(WorkspaceCode::NoWorkspace));
                assert!(diagnostic.help.is_some());
            }
            (found, want) => panic!("from {start} as {scope:?}: {found:?}, wanted {want:?}"),
        }
    }

    // Without a home workspace: a project is still found, and outside one
    // a single error says how to create either.
    for variables in [
        &[][..],
        &[("HOME", "/home/nobody")],
        &[("HOME", "relative")],
        &[("XDG_CONFIG_HOME", "/srv/data")],
        // Something that is not a directory where the workspace would be.
        &[("XDG_CONFIG_HOME", "/home/u/work/app/gripsack.toml")],
    ] {
        let host = host(variables);
        let found = discover(&fs, &host, Path::new("/home/u/work/app/src"), Any).unwrap();
        assert_eq!(
            (found.path.as_path(), found.kind),
            (Path::new(app), Project)
        );
        for scope in [Any, Scope::Home] {
            let report = discover(&fs, &host, Path::new("/srv/data"), scope).unwrap_err();
            let [diagnostic] = report.diagnostics() else {
                panic!("one error: {report:?}");
            };
            assert_eq!(diagnostic.code, Code::Workspace(WorkspaceCode::NoWorkspace));
            assert!(diagnostic.message.starts_with("no workspace found"));
            assert!(
                diagnostic
                    .help
                    .as_ref()
                    .unwrap()
                    .contains("grip init --home")
            );
        }
        // The home workspace's own directory is then a project like another.
        let found = discover(&fs, &host, Path::new("/home/u/dotfiles/home"), Any).unwrap();
        assert_eq!(
            (found.path.as_path(), found.kind),
            (Path::new(dotfiles), Project)
        );
    }

    // `XDG_CONFIG_HOME` comes before `~/.config`, when it is an absolute path.
    file(&fs, "/etc/xdg/gripsack/gripsack.toml", b"# home\n");
    let xdg = host(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "/etc/xdg")]);
    let found = discover(&fs, &xdg, Path::new("/srv/data"), Any).unwrap();
    assert_eq!(
        (found.path.as_path(), found.kind),
        (Path::new("/etc/xdg/gripsack"), Home)
    );
    let found = discover(&fs, &xdg, Path::new(dotfiles), Any).unwrap();
    assert_eq!(
        found.kind, Project,
        "the link in ~/.config is not looked at"
    );
    let relative = host(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "etc/xdg")]);
    let found = discover(&fs, &relative, Path::new("/srv/data"), Any).unwrap();
    assert_eq!(found.path, Path::new(dotfiles));

    // A home workspace directory with no file in it is not one.
    let empty = MemFs::new();
    dir(&empty, "/home/u/.config/gripsack");
    dir(&empty, "/work");
    assert!(discover(&empty, &host(HOME), Path::new("/work"), Any).is_err());
    assert!(discover(&empty, &host(HOME), Path::new("/work"), Scope::Home).is_err());
}

#[test]
fn the_choice_is_a_function_of_what_was_seen() {
    let seen = |ancestors: &[bool], home: bool, home_at: Option<usize>| Seen {
        ancestors: ancestors.to_vec(),
        home,
        home_at,
    };
    use Scope::ProjectOrHome as Any;
    for (scope, seen, want) in [
        (Any, seen(&[], false, None), Choice::Nothing),
        (Any, seen(&[false, false], false, None), Choice::Nothing),
        (Any, seen(&[false, false], true, None), Choice::Home),
        (
            Any,
            seen(&[true, true], true, None),
            Choice::Ancestor(0, Kind::Project),
        ),
        (
            Any,
            seen(&[false, true, true], true, None),
            Choice::Ancestor(1, Kind::Project),
        ),
        (
            Any,
            seen(&[false, false, true], false, None),
            Choice::Ancestor(2, Kind::Project),
        ),
        // The start is inside the home workspace.
        (
            Any,
            seen(&[false, true, false], true, Some(1)),
            Choice::Ancestor(1, Kind::Home),
        ),
        // A project inside the home workspace is nearer.
        (
            Any,
            seen(&[true, false, true], true, Some(2)),
            Choice::Ancestor(0, Kind::Project),
        ),
        // The home workspace's directory without its file, below a project.
        (
            Any,
            seen(&[false, false, true], false, Some(1)),
            Choice::Ancestor(2, Kind::Project),
        ),
        // A home command never looks at the ancestors.
        (Scope::Home, seen(&[true, true], true, None), Choice::Home),
        (
            Scope::Home,
            seen(&[true, true], false, None),
            Choice::Nothing,
        ),
        (Scope::Home, seen(&[true], true, Some(0)), Choice::Home),
    ] {
        assert_eq!(choose(scope, &seen), want, "{scope:?} {seen:?}");
    }
}

fn kind(fs: &MemFs, path: &str) -> Option<ObjectKind> {
    let (parent, leaf) = path.rsplit_once('/').unwrap();
    fs.metadata(&dir(fs, parent), &name(leaf))
        .ok()
        .map(|metadata| metadata.kind)
}

fn text(fs: &MemFs, path: &str) -> String {
    let (parent, leaf) = path.rsplit_once('/').unwrap();
    String::from_utf8(fs.read(&dir(fs, parent), &name(leaf)).unwrap()).unwrap()
}

#[test]
fn init_writes_a_file_that_reads_and_never_replaces_one() {
    let fs = MemFs::new();
    dir(&fs, "/work/new");
    let done = init(&fs, &host(HOME), Path::new("/work/new"), false).unwrap();
    assert_eq!(
        done,
        Initialized {
            manifest: PathBuf::from("/work/new/gripsack.toml"),
            wrote_manifest: true,
            home_tree: None,
            link: None,
        }
    );
    assert_eq!(text(&fs, "/work/new/gripsack.toml"), STARTER);
    let listed = fs.read_dir(&dir(&fs, "/work/new")).unwrap();
    assert_eq!(
        listed,
        [name("gripsack.toml")],
        "nothing else is left behind"
    );
    assert_eq!(kind(&fs, "/home"), None, "no home workspace is made");

    // The starter file is a valid, empty workspace with a commented tool.
    let mut sources = Sources::new();
    let manifest =
        gripsack_manifest::read(sources.add(workspace::MANIFEST, STARTER), STARTER).unwrap();
    assert!(manifest.tools().is_empty());
    assert!(STARTER.contains("[tools]\n# "));
    let found = discover(
        &fs,
        &host(HOME),
        Path::new("/work/new"),
        Scope::ProjectOrHome,
    )
    .unwrap();
    assert_eq!(found.kind, Kind::Project);

    // A second `init`, and one over a file of the user's, change nothing.
    file(&fs, "/work/mine/gripsack.toml", b"[tools]\n");
    for directory in ["/work/new", "/work/mine"] {
        let before = text(&fs, &format!("{directory}/gripsack.toml"));
        let report = init(&fs, &host(HOME), Path::new(directory), false).unwrap_err();
        let diagnostic = &report.diagnostics()[0];
        assert_eq!(diagnostic.code, Code::Workspace(WorkspaceCode::InitRefused));
        assert!(
            diagnostic
                .message
                .ends_with("gripsack.toml` exists already")
        );
        assert!(diagnostic.help.is_some());
        assert_eq!(text(&fs, &format!("{directory}/gripsack.toml")), before);
        assert_eq!(fs.read_dir(&dir(&fs, directory)).unwrap().len(), 1);
    }
    // Something else of that name is not replaced either.
    dir(&fs, "/work/odd/gripsack.toml");
    assert!(init(&fs, &host(HOME), Path::new("/work/odd"), false).is_err());
    assert_eq!(kind(&fs, "/work/odd/gripsack.toml"), Some(ObjectKind::Dir));
    link(
        &fs,
        "/work/linked/gripsack.toml",
        "/work/mine/gripsack.toml",
    );
    assert!(init(&fs, &host(HOME), Path::new("/work/linked"), false).is_err());
    assert_eq!(text(&fs, "/work/mine/gripsack.toml"), "[tools]\n");

    // A directory that does not exist is not created.
    let report = init(&fs, &host(HOME), Path::new("/work/absent"), false).unwrap_err();
    assert_eq!(
        report.diagnostics()[0].code,
        Code::Workspace(WorkspaceCode::InitRefused)
    );
    assert_eq!(kind(&fs, "/work/absent"), None);
}

#[test]
fn init_home_makes_the_directory_the_home_workspace() {
    // A fresh clone of a dotfiles repository: its file is kept.
    let fs = MemFs::new();
    file(&fs, "/home/u/dotfiles/gripsack.toml", b"[tools]\n");
    dir(&fs, "/home/u/elsewhere");
    let host = host(HOME);
    let done = init(&fs, &host, Path::new("/home/u/dotfiles"), true).unwrap();
    assert_eq!(
        done,
        Initialized {
            manifest: PathBuf::from("/home/u/dotfiles/gripsack.toml"),
            wrote_manifest: false,
            home_tree: Some(PathBuf::from("/home/u/dotfiles/home")),
            link: Some(PathBuf::from("/home/u/.config/gripsack")),
        }
    );
    assert_eq!(text(&fs, "/home/u/dotfiles/gripsack.toml"), "[tools]\n");
    assert_eq!(kind(&fs, "/home/u/dotfiles/home"), Some(ObjectKind::Dir));
    let target = fs
        .read_link(&dir(&fs, "/home/u/.config"), &name("gripsack"))
        .unwrap();
    assert_eq!(target, Path::new("/home/u/dotfiles"));
    // It is now what every home command finds, from anywhere.
    let found = discover(&fs, &host, Path::new("/home/u/elsewhere"), Scope::Home).unwrap();
    assert_eq!(
        (found.path.as_path(), found.kind),
        (Path::new("/home/u/dotfiles"), Kind::Home)
    );

    // Again: nothing to do, nothing changed, no error.
    let again = init(&fs, &host, Path::new("/home/u/.config/gripsack"), true).unwrap();
    assert_eq!(
        (again.wrote_manifest, again.home_tree, again.link),
        (false, None, None)
    );

    // Another directory does not replace it, and is left untouched.
    let report = init(&fs, &host, Path::new("/home/u/elsewhere"), true).unwrap_err();
    let diagnostic = &report.diagnostics()[0];
    assert_eq!(diagnostic.code, Code::Workspace(WorkspaceCode::InitRefused));
    assert!(
        diagnostic
            .message
            .starts_with("a home workspace exists already")
    );
    assert!(
        fs.read_dir(&dir(&fs, "/home/u/elsewhere"))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        fs.read_link(&dir(&fs, "/home/u/.config"), &name("gripsack"))
            .unwrap(),
        Path::new("/home/u/dotfiles")
    );

    // An empty directory gets the starter file as well; `XDG_CONFIG_HOME`
    // says where the link goes.
    let fs = MemFs::new();
    dir(&fs, "/data/dots");
    dir(&fs, "/xdg");
    let xdg = self::host(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "/xdg")]);
    let done = init(&fs, &xdg, Path::new("/data/dots"), true).unwrap();
    assert!(done.wrote_manifest);
    assert_eq!(done.link, Some(PathBuf::from("/xdg/gripsack")));
    assert_eq!(text(&fs, "/data/dots/gripsack.toml"), STARTER);
    assert_eq!(kind(&fs, "/home"), None);

    // The home workspace's own directory needs no link.
    let fs = MemFs::new();
    dir(&fs, "/home/u/.config/gripsack");
    let done = init(&fs, &host, Path::new("/home/u/.config/gripsack"), true).unwrap();
    assert_eq!((done.wrote_manifest, done.link), (true, None));
    assert_eq!(kind(&fs, "/home/u/.config/gripsack"), Some(ObjectKind::Dir));

    // With no home directory there is nowhere to put it, and nothing is written.
    let fs = MemFs::new();
    dir(&fs, "/data/dots");
    let report = init(&fs, &self::host(&[]), Path::new("/data/dots"), true).unwrap_err();
    assert_eq!(
        report.diagnostics()[0].code,
        Code::Workspace(WorkspaceCode::InitRefused)
    );
    assert!(fs.read_dir(&dir(&fs, "/data/dots")).unwrap().is_empty());
}
