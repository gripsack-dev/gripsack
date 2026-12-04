//! Spec: docs/spec/manifest.md
//!
//! The newtypes: what each constructor accepts and refuses.

use gripsack_manifest::names::*;

fn accepts<T, E: std::fmt::Debug>(new: impl Fn(&str) -> Result<T, E>, texts: &[&str]) {
    for text in texts {
        if let Err(error) = new(text) {
            panic!("{text:?} is refused: {error:?}");
        }
    }
}

fn refuses<T, E>(new: impl Fn(&str) -> Result<T, E>, texts: &[&str]) {
    for text in texts {
        assert!(new(text).is_err(), "{text:?} is accepted");
    }
}

#[test]
fn names() {
    let long = "a".repeat(64);
    let too_long = "a".repeat(65);
    accepts(
        ToolName::new,
        &[
            "ripgrep", "7zip", "gh-dash", "c++", "node.js", "a_b", &long, "default",
        ],
    );
    refuses(
        ToolName::new,
        &[
            "", "Ripgrep", "-x", ".x", "_x", "a b", "a/b", "a@b", "a:b", "é", &too_long,
        ],
    );
    accepts(EnvName::new, &["cpp", "work", "laptop-2"]);
    refuses(
        EnvName::new,
        &["default", "", "user@host", "a:b", "a/b", "Work"],
    );
    accepts(HookName::new, &["fonts", "clangd-gcc15"]);
    refuses(HookName::new, &["", "Fonts"]);
    accepts(
        CommandName::new,
        &[
            "rg",
            "g++",
            "c++",
            "python3.13",
            "[",
            "x86_64-conda-linux-gnu-gcc",
        ],
    );
    refuses(CommandName::new, &["", ".", "..", "bin/rg", "a\0b"]);
    accepts(
        VarName::new,
        &["EDITOR", "_x", "a1", "MANPATH", "path", "Path"],
    );
    refuses(VarName::new, &["", "PATH", "1A", "A-B", "A B", "A=B", "É"]);
}

#[test]
fn paths_and_destinations() {
    accepts(
        RelPath::new,
        &[
            "a",
            "a/b",
            ".config/x",
            "windows/retro-amber.omp.json",
            "a b/c",
            "...",
            "a@b",
        ],
    );
    refuses(
        RelPath::new,
        &[
            "", "/a", "a/", "a//b", ".", "..", "a/./b", "a/../b", "~/a", "~", "a\0b",
        ],
    );
    accepts(
        Destination::new,
        &[
            "~/.bashrc",
            "~/.config/git/config",
            "/mnt/c/Users/me/x.json",
            "/usr/local/bin/x",
            "~/a b",
        ],
    );
    refuses(
        Destination::new,
        &[
            "", "~", "~/", "/", "a", "./a", "~user/a", "~/a/", "~/a//b", "~/../a", "/a/./b",
            "~/a\0",
        ],
    );
    let destination = Destination::new("~/.Config/X").unwrap();
    assert_eq!(destination.under_home(), Some(".Config/X"));
    assert_eq!(destination.folded(), "~/.config/x");
    assert_eq!(Destination::new("/etc/x").unwrap().under_home(), None);
    assert_eq!(
        destination.as_str(),
        "~/.Config/X",
        "a name is never converted"
    );
}

#[test]
fn globs() {
    accepts(
        Glob::name,
        &[
            "fish-static-amd64-*.tar.xz",
            "*",
            "?",
            "a",
            "libflyline.so.*",
            "[x]",
        ],
    );
    refuses(Glob::name, &["", "a/b", "a\0"]);
    accepts(
        Glob::path,
        &[
            "*.bak",
            "**/README.md",
            "bin/g++",
            "a/**/b",
            "**",
            "libflyline.so.*",
            "a/*/b?",
        ],
    );
    refuses(
        Glob::path,
        &[
            "", "/a", "a/", "./a", "../a", "a**", "**a/b", "a/***", "~/a",
        ],
    );
}

#[test]
fn sources() {
    accepts(
        Owner::new,
        &["BurntSushi", "astral-sh", "a", "team_corp", "0x"],
    );
    refuses(
        Owner::new,
        &["", "-a", "a b", "a/b", "a.b", &"a".repeat(40)],
    );
    accepts(
        Repo::new,
        &[
            "ripgrep",
            "fish-shell",
            "gripsack-dev.github.io",
            "_x",
            ".github",
        ],
    );
    refuses(
        Repo::new,
        &["", ".", "..", "a/b", "a b", "a@1", &"a".repeat(101)],
    );
    accepts(
        PackageName::new,
        &[
            "python",
            "sysroot_linux-64",
            "_openmp_mutex",
            "r-base",
            "7zip",
            "ruamel.yaml",
        ],
    );
    refuses(
        PackageName::new,
        &[
            "",
            "Python",
            "-x",
            ".x",
            "a b",
            "a=1",
            "conda-forge::python",
        ],
    );
    accepts(
        MatchSpec::new,
        &[
            "pytest",
            "gxx=15",
            "yaml=0.2.5",
            "sysroot_linux-64=2.39",
            "numpy>=2,<3",
            "numpy >=2",
            "python 3.13",
            "a==1.0|==2.0",
            "a=1.*",
            "a~=1.2",
            "a!=1",
        ],
    );
    refuses(
        MatchSpec::new,
        &[
            "",
            "=1",
            "a=",
            "a>=",
            "Numpy",
            "conda-forge::a",
            "a[build=x]",
            "a >= 1",
            "a=1 b",
            "a,b",
        ],
    );
    accepts(
        Channel::new,
        &[
            "conda-forge",
            "bioconda",
            "nvidia/label/cuda-12.4.0",
            "https://conda.corp.example/internal",
        ],
    );
    refuses(
        Channel::new,
        &[
            "",
            "conda forge",
            "/x",
            "x/",
            "http://conda.corp.example/x",
            "https://u:p@conda.corp.example/x",
            "-x",
        ],
    );
    accepts(
        GithubHost::new,
        &[
            "ghe.corp.example",
            "git.example",
            "a-b.c-d.example",
            "1.example",
        ],
    );
    refuses(
        GithubHost::new,
        &[
            "",
            "github.com",
            "ghe",
            "GHE.corp.example",
            "https://ghe.corp.example",
            "ghe.corp.example:443",
            "ghe.corp.example/",
            "u@ghe.corp.example",
            "ghe..example",
            ".ghe.example",
            "ghe.example.",
            "-ghe.example",
            "ghe-.example",
            "ghe_x.example",
            &format!("{}.example", "a".repeat(250)),
        ],
    );
}

#[test]
fn urls() {
    accepts(
        HttpsUrl::new,
        &[
            "https://example.org",
            "https://example.org/",
            "https://example.org:8443/a/b?x=1#y",
            "https://EXAMPLE.org/a%20b",
            "https://github.com/jqlang/jq/releases/download/jq-1.8.1/jq-linux-amd64",
            "https://example.org/a@b",
        ],
    );
    refuses(
        HttpsUrl::new,
        &[
            "",
            "example.org",
            "http://example.org/",
            "HTTPS://example.org/",
            "https://",
            "https:///a",
            "https://u@example.org/",
            "https://u:p@example.org/",
            "https://example.org:x/",
            "https://example.org:/",
            "https://example.org/a b",
            "https://exämple.org/",
            "https://example.org/é",
            "https://[::1]/",
            "ftp://example.org/",
            "file:///etc/passwd",
        ],
    );
    accepts(
        GitUrl::new,
        &[
            "https://github.com/tmux-plugins/tpm",
            "https://git.example/a/b.git",
            "ssh://git@git.example/a/b",
            "ssh://git.example:2222/a/b",
            "ssh://git@git.example/a@b",
        ],
    );
    refuses(
        GitUrl::new,
        &[
            "",
            "git@github.com:a/b",
            "https://u@git.example/a",
            "https://u:p@git.example/a",
            "ssh://u:p@git.example/a",
            "ssh://@git.example/a",
            "git://git.example/a",
            "http://git.example/a",
            "https://git.example",
            "https://git.example/",
            "https://git.example/a?x",
            "https://git.example/a#x",
            "file:///a",
        ],
    );
    accepts(
        UrlPrefix::new,
        &[
            "https://github.com/",
            "https://mirror.corp.example/github/",
            "https://mirror.corp.example:8443/a/b/",
        ],
    );
    refuses(
        UrlPrefix::new,
        &[
            "",
            "https://github.com",
            "https://github.com/a",
            "http://github.com/",
            "https://u:p@github.com/",
            "https://u@github.com/",
            "https://github.com/?x",
            "https://github.com/#x",
            "https://github.com/a/?x=/",
            "github.com/",
        ],
    );
}

#[test]
fn versions() {
    accepts(Version::new, &["2.28", "2.17", "2.5", "3.0", "0.1"]);
    refuses(
        Version::new,
        &[
            "",
            "2",
            "2.",
            ".28",
            "2.28.1",
            "2.05",
            "02.5",
            "2.x",
            "v2.28",
            " 2.28",
            "2.28 ",
            "+2.28",
            "2.-1",
            "99999999999.1",
        ],
    );
    let version = Version::new("2.28").unwrap();
    assert_eq!((version.major(), version.minor()), (2, 28));
    assert_eq!(version.to_string(), "2.28");
    assert!(Version::new("2.9").unwrap() < version, "numbers, not text");

    let release = |text: &str| VersionReq::new(VersionKind::Release, text);
    accepts(
        release,
        &[
            "14",
            "0.25",
            "v0.11.5",
            "1.0.0-rc1",
            "jq-1.8.1",
            "2024.01.01",
            "1.0+build",
        ],
    );
    refuses(
        release,
        &[
            "",
            ">=1",
            "^1",
            "~1",
            "1 2",
            "1,2",
            "*",
            ".1",
            "-1",
            "1/2",
            "1@2",
            &"1".repeat(129),
        ],
    );
    let conda = |text: &str| VersionReq::new(VersionKind::Conda, text);
    accepts(
        conda,
        &[
            "3.13",
            "15",
            ">=3.12,<3.14",
            "3.13.*",
            "==3.13.1",
            "!=3.13.0",
            "~=3.13",
            ">=2|<1",
            "=3.13",
            "1!2.0",
        ],
    );
    refuses(
        conda,
        &[
            "",
            ">=",
            ">=3.12,",
            ",3",
            "3 13",
            ">= 3",
            "3.13 or newer",
            "^3",
            ">=3.12 <3.14",
        ],
    );
    let git = |text: &str| VersionReq::new(VersionKind::GitRef, text);
    accepts(
        git,
        &[
            "main",
            "v3.1.0",
            "release/1.0",
            "0123456789abcdef0123456789abcdef01234567",
            "feature/a-b_c.d",
        ],
    );
    refuses(
        git,
        &[
            "", "/main", "main/", "a..b", "a//b", "a b", "-x", "a~1", "a^", "a:b", "HEAD@{1}",
        ],
    );
}
