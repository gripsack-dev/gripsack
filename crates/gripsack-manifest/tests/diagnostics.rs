//! Spec: docs/spec/manifest.md
//!
//! One test per diagnostic code of the reader: the code, the span and, where
//! there is one right answer, the help line. The exact reports are the
//! fixtures of `fixtures.rs`.

mod support;

use gripsack_manifest::diag::{Code, DeclarationCode, DeployCode, FileCode, Severity};
use support::{codes, diagnostics, refused};

#[test]
fn e0101_toml_syntax_or_duplicate_key() {
    refused(
        "[tools]\na = \"conda:a\"\na = \"conda:b\"\n",
        Code::File(FileCode::TomlSyntax),
        "a",
    );
    refused(
        "[tools]\n[tools]\n",
        Code::File(FileCode::TomlSyntax),
        "tools",
    );
    assert_eq!(codes("[tools\n"), [Code::File(FileCode::TomlSyntax)]);
    assert_eq!(codes("a = \n"), [Code::File(FileCode::TomlSyntax)]);
    // A file that does not parse is not lowered: nothing else is reported.
    assert_eq!(
        codes("colour = 1\n[tools\n"),
        [Code::File(FileCode::TomlSyntax)]
    );
}

#[test]
fn e0102_unknown_key() {
    let diagnostic = refused(
        "[home]\nkeep = 3\n",
        Code::File(FileCode::UnknownKey),
        "keep",
    );
    assert_eq!(
        diagnostic.help.as_deref(),
        Some("`[home]` takes `keep_generations`, `exclude` and `bin`")
    );
    refused("[packages]\n", Code::File(FileCode::UnknownKey), "packages");
    refused(
        "schema_version = 1\n",
        Code::File(FileCode::UnknownKey),
        "schema_version",
    );
    refused(
        "[tools]\na = { conda = \"a\", layout = \"relocatable\" }\n",
        Code::File(FileCode::UnknownKey),
        "layout",
    );
}

#[test]
fn e0103_wrong_type() {
    refused("tools = 1\n", Code::File(FileCode::WrongType), "1");
    refused("[env]\nA = 1\n", Code::File(FileCode::WrongType), "1");
    refused(
        "[home]\nkeep_generations = -1\n",
        Code::File(FileCode::WrongType),
        "-1",
    );
    refused(
        "[home]\nkeep_generations = 4294967296\n",
        Code::File(FileCode::WrongType),
        "4294967296",
    );
    refused(
        "[home]\nkeep_generations = 99999999999999999999\n",
        Code::File(FileCode::WrongType),
        "99999999999999999999",
    );
    refused(
        "[home]\nkeep_generations = 2.0\n",
        Code::File(FileCode::WrongType),
        "2.0",
    );
    let diagnostic = refused(
        "[files]\n\"~/.x\" = \"symlink\"\n",
        Code::File(FileCode::WrongType),
        "\"symlink\"",
    );
    assert!(
        diagnostic
            .help
            .unwrap()
            .contains("\"link\", \"copy\" or \"block\"")
    );
    refused(
        "[defaults]\nlibc = \"uclibc\"\n",
        Code::File(FileCode::WrongType),
        "\"uclibc\"",
    );
    refused(
        "[env]\nA = \"a\\u0000b\"\n",
        Code::File(FileCode::WrongType),
        "\"a\\u0000b\"",
    );
    refused(
        "[[tools]]\nname = \"a\"\n",
        Code::File(FileCode::WrongType),
        "[[tools]]",
    );
}

#[test]
fn e0104_unknown_source_or_malformed_tool_string() {
    let diagnostic = refused(
        "[tools]\na = \"npm:a\"\n",
        Code::File(FileCode::UnknownSource),
        "\"npm:a\"",
    );
    assert!(
        diagnostic
            .help
            .unwrap()
            .contains("`github:`, `conda:`, `git:`, `url:` and `path:`")
    );
    refused(
        "[tools]\na = \"ripgrep\"\n",
        Code::File(FileCode::UnknownSource),
        "\"ripgrep\"",
    );
    refused(
        "[tools]\na = \"github:ripgrep\"\n",
        Code::File(FileCode::UnknownSource),
        "\"github:ripgrep\"",
    );
    refused(
        "[tools]\na = \"GitHub:o/r\"\n",
        Code::File(FileCode::UnknownSource),
        "\"GitHub:o/r\"",
    );
    refused(
        "[tools]\na = \"url:ftp://h.example/x\"\n",
        Code::File(FileCode::UnknownSource),
        "\"url:ftp://h.example/x\"",
    );
    refused(
        "[tools]\na = \"git:https://h.example/\"\n",
        Code::File(FileCode::UnknownSource),
        "\"git:https://h.example/\"",
    );
    refused(
        "[tools]\na = { version = \"1\" }\n",
        Code::File(FileCode::UnknownSource),
        "{ version = \"1\" }",
    );
    refused(
        "[tools]\na = { url = \"https://h.example/x\", path = \"x\" }\n",
        Code::File(FileCode::UnknownSource),
        "path",
    );
}

#[test]
fn e0105_invalid_name() {
    refused(
        "[tools]\nA = \"conda:a\"\n",
        Code::File(FileCode::InvalidName),
        "A",
    );
    refused(
        &format!("[tools]\n{} = \"conda:a\"\n", "a".repeat(65)),
        Code::File(FileCode::InvalidName),
        &"a".repeat(65),
    );
    refused(
        "[env]\n\"A B\" = \"1\"\n",
        Code::File(FileCode::InvalidName),
        "\"A B\"",
    );
    refused(
        "[hooks]\n\"a/b\" = \"hooks/a.sh\"\n",
        Code::File(FileCode::InvalidName),
        "\"a/b\"",
    );
    refused(
        "[tools]\na = { conda = \"a\", bin = [\"..\"] }\n",
        Code::File(FileCode::InvalidName),
        "\"..\"",
    );
    let diagnostic = refused(
        "[environments.default]\n",
        Code::File(FileCode::InvalidName),
        "default",
    );
    assert!(diagnostic.help.unwrap().contains("top-level tables"));
    refused(
        "[environments.\"a@b\"]\n",
        Code::File(FileCode::InvalidName),
        "\"a@b\"",
    );
}

#[test]
fn e0106_invalid_path_or_destination() {
    refused(
        "[files]\n\"bashrc\" = \"copy\"\n",
        Code::File(FileCode::InvalidPath),
        "\"bashrc\"",
    );
    refused(
        "[files]\n\"~\" = \"copy\"\n",
        Code::File(FileCode::InvalidPath),
        "\"~\"",
    );
    refused(
        "[files]\n\"/a/../b\" = \"copy\"\n",
        Code::File(FileCode::InvalidPath),
        "\"/a/../b\"",
    );
    refused(
        "[files]\n\"/a/\" = \"copy\"\n",
        Code::File(FileCode::InvalidPath),
        "\"/a/\"",
    );
    refused(
        "[files]\n\"~/.x\" = { copy = \"/etc/x\" }\n",
        Code::File(FileCode::InvalidPath),
        "\"/etc/x\"",
    );
    refused(
        "[hooks]\na = \"../a.sh\"\n",
        Code::File(FileCode::InvalidPath),
        "\"../a.sh\"",
    );
    refused(
        "[tools]\na = \"path:\"\n",
        Code::File(FileCode::InvalidPath),
        "\"path:\"",
    );
    refused(
        "[tools]\na = { conda = \"a\", bin = [{ b = \"\" }] }\n",
        Code::File(FileCode::InvalidPath),
        "\"\"",
    );
}

#[test]
fn e0107_invalid_glob() {
    refused(
        "[home]\nexclude = [\"/x\"]\n",
        Code::File(FileCode::InvalidGlob),
        "\"/x\"",
    );
    refused(
        "[home]\nexclude = [\"a/**b\"]\n",
        Code::File(FileCode::InvalidGlob),
        "\"a/**b\"",
    );
    refused(
        "[tools]\na = { github = \"o/r\", asset = \"a/b\" }\n",
        Code::File(FileCode::InvalidGlob),
        "\"a/b\"",
    );
    refused(
        "[tools]\nt = \"conda:t\"\n[files]\n\"~/.x\" = { tool = \"t\", path = \"\" }\n",
        Code::File(FileCode::InvalidGlob),
        "\"\"",
    );
}

#[test]
fn e0108_invalid_version_requirement() {
    refused(
        "[tools]\na = \"github:o/r@\"\n",
        Code::File(FileCode::InvalidVersion),
        "\"github:o/r@\"",
    );
    refused(
        "[tools]\na = \"github:o/r@^1\"\n",
        Code::File(FileCode::InvalidVersion),
        "\"github:o/r@^1\"",
    );
    refused(
        "[tools]\na = { conda = \"a\", version = \"3 13\" }\n",
        Code::File(FileCode::InvalidVersion),
        "\"3 13\"",
    );
    refused(
        "[tools]\na = { conda = \"a\", with = [\"b==\"] }\n",
        Code::File(FileCode::InvalidVersion),
        "\"b==\"",
    );
    refused(
        "[tools]\na = { conda = \"a\", glibc = \"2.28.1\" }\n",
        Code::File(FileCode::InvalidVersion),
        "\"2.28.1\"",
    );
    refused(
        "[defaults]\nglibc = \"new\"\n",
        Code::File(FileCode::InvalidVersion),
        "\"new\"",
    );
    assert!(codes("[tools]\na = { conda = \"a\", version = \">=3.12,<3.14\" }\n").is_empty());
}

#[test]
fn e0109_key_not_valid_for_this_source() {
    let diagnostic = refused(
        "[tools]\na = { conda = \"a\", host = \"ghe.corp.example\" }\n",
        Code::File(FileCode::KeyNotForSource),
        "host",
    );
    assert_eq!(
        diagnostic.help.as_deref(),
        Some("remove it; `host` belongs to `github` tools")
    );
    refused(
        "[tools]\na = { git = \"https://h.example/r\", glibc = \"2.28\" }\n",
        Code::File(FileCode::KeyNotForSource),
        "glibc",
    );
    refused(
        "[tools]\na = { path = \"vendor/a\", glibc = \"2.28\" }\n",
        Code::File(FileCode::KeyNotForSource),
        "glibc",
    );
    refused(
        "[tools]\na = { github = \"o/r\", with = [\"b\"] }\n",
        Code::File(FileCode::KeyNotForSource),
        "with",
    );
    refused(
        "[tools]\na = { url = \"https://h.example/a\", asset = \"a\" }\n",
        Code::File(FileCode::KeyNotForSource),
        "asset",
    );
    // `glibc` is valid on downloads (D-0029) and `bin` on every source.
    for tool in [
        "{ github = \"o/r\", glibc = \"2.28\", bin = [] }",
        "{ url = \"https://h.example/a\", glibc = \"2.28\", bin = [] }",
        "{ conda = \"a\", glibc = \"2.28\", bin = [] }",
        "{ git = \"https://h.example/r\", bin = [\"a\"], version = \"main\" }",
        "{ path = \"vendor/a\", bin = [\"a\"] }",
    ] {
        assert!(
            codes(&format!("[tools]\na = {tool}\n")).is_empty(),
            "{tool}"
        );
    }
}

#[test]
fn e0110_invalid_download_mirror() {
    let diagnostic = refused(
        "[mirrors]\n\"https://github.com\" = \"https://m.example/gh/\"\n",
        Code::File(FileCode::InvalidMirror),
        "\"https://github.com\"",
    );
    assert_eq!(
        diagnostic.help.as_deref(),
        Some("write \"https://github.com/\"")
    );
    for mirror in [
        "http://m.example/",
        "https://u:p@m.example/",
        "https://m.example/x",
        "https://m.example/?q=1",
        "https://m.example/#f",
    ] {
        refused(
            &format!("[environments.work.mirrors]\n\"https://github.com/\" = \"{mirror}\"\n"),
            Code::File(FileCode::InvalidMirror),
            &format!("\"{mirror}\""),
        );
    }
}

#[test]
fn e0111_invalid_host() {
    for host in [
        "https://ghe.corp.example",
        "ghe.corp.example:8443",
        "github.com",
        "ghe.corp.example/x",
        "u@ghe.corp.example",
        "Ghe.corp.example",
        "ghe",
        "ghe..example",
        "-ghe.example",
        "",
    ] {
        refused(
            &format!("[tools]\na = {{ github = \"o/r\", host = \"{host}\" }}\n"),
            Code::File(FileCode::InvalidHost),
            &format!("\"{host}\""),
        );
    }
    let diagnostic = refused(
        "[tools]\na = { github = \"o/r\", host = \"github.com\" }\n",
        Code::File(FileCode::InvalidHost),
        "\"github.com\"",
    );
    assert!(diagnostic.help.unwrap().starts_with("remove the line"));
}

#[test]
fn e0120_tool_name_used_twice() {
    let text = "[tools]\na = \"conda:a\"\n[environments.x.tools]\na = \"conda:b\"\n";
    let diagnostic = refused(text, Code::Declaration(DeclarationCode::DuplicateTool), "a");
    assert_eq!(
        diagnostic.primary.unwrap().start as usize,
        text.rfind("a = ").unwrap()
    );
    assert_eq!(diagnostic.labels.len(), 1);
    assert_eq!(support::covered(text, diagnostic.labels[0].0), "a");
    assert_eq!(
        diagnostic.labels[0].0.start as usize,
        text.find("a = ").unwrap()
    );
    // Between two named environments as well.
    assert_eq!(
        codes("[environments.x.tools]\na = \"conda:a\"\n[environments.y.tools]\na = \"conda:a\"\n"),
        [Code::Declaration(DeclarationCode::DuplicateTool)]
    );
}

#[test]
fn e0121_unknown_tool() {
    refused(
        "[files]\n\"~/.x\" = { tool = \"t\" }\n",
        Code::Declaration(DeclarationCode::UnknownTool),
        "\"t\"",
    );
    refused(
        "[tools]\nt = \"conda:t\"\n[hooks]\nh = { run = \"h.sh\", env = { A = { tool = \"u\" } } }\n",
        Code::Declaration(DeclarationCode::UnknownTool),
        "\"u\"",
    );
    // A tool of any environment can be named from any table: names are unique in the file.
    assert!(codes("[environments.cpp.tools]\ngcc = \"conda:gcc\"\n[hooks]\nh = { run = \"h.sh\", env = { A = { tool = \"gcc\", path = \"bin/g++\" } } }\n").is_empty());
}

#[test]
fn e0122_unknown_environment_in_the_file() {
    let diagnostic = refused(
        "[environments.a]\nextends = [\"b\"]\n",
        Code::Declaration(DeclarationCode::UnknownEnvironment),
        "\"b\"",
    );
    assert_eq!(diagnostic.notes, ["this file has no other environment"]);
}

#[test]
fn e0123_path_in_env() {
    refused(
        "[env]\nPATH = \"/bin\"\n",
        Code::Declaration(DeclarationCode::PathInEnv),
        "PATH",
    );
    refused(
        "[environments.a.env]\nPATH = \"/bin\"\n",
        Code::Declaration(DeclarationCode::PathInEnv),
        "PATH",
    );
    refused(
        "[hooks]\nh = { run = \"h.sh\", env = { PATH = \"/bin\" } }\n",
        Code::Declaration(DeclarationCode::PathInEnv),
        "PATH",
    );
    // Only the variable itself: a name that contains it is a name.
    assert!(codes("[env]\nMANPATH = \"/man\"\npath = \"x\"\n").is_empty());
}

#[test]
fn e0124_unsupported_schema() {
    let diagnostic = refused(
        "schema = 2\n",
        Code::Declaration(DeclarationCode::UnsupportedSchema),
        "2",
    );
    assert!(diagnostic.message.contains("this file needs a newer grip"));
    refused(
        "schema = 0\n",
        Code::Declaration(DeclarationCode::UnsupportedSchema),
        "0",
    );
    assert!(codes("schema = 1\n").is_empty());
}

#[test]
fn e0127_invalid_extends() {
    refused(
        "[environments.a]\nextends = [\"a\"]\n",
        Code::Declaration(DeclarationCode::InvalidExtends),
        "\"a\"",
    );
    let twice = "[environments.b]\n[environments.a]\nextends = [\"b\", \"b\"]\n";
    assert_eq!(
        refused(
            twice,
            Code::Declaration(DeclarationCode::InvalidExtends),
            "\"b\""
        )
        .primary
        .unwrap()
        .start as usize,
        twice.rfind("\"b\"").unwrap()
    );
    let nested = "[environments.c]\n[environments.b]\nextends = [\"c\"]\n[environments.a]\nextends = [\"b\"]\n";
    let diagnostic = refused(
        nested,
        Code::Declaration(DeclarationCode::InvalidExtends),
        "\"b\"",
    );
    assert_eq!(
        diagnostic.help.as_deref(),
        Some("list its layers here instead of \"b\": \"c\", \"b\"")
    );
    // Two environments that extend each other: each is refused, so no cycle can be written.
    assert_eq!(
        codes("[environments.a]\nextends = [\"b\"]\n[environments.b]\nextends = [\"a\"]\n"),
        [
            Code::Declaration(DeclarationCode::InvalidExtends),
            Code::Declaration(DeclarationCode::InvalidExtends)
        ]
    );
}

#[test]
fn e0129_destination_given_twice_in_two_cases() {
    refused(
        "[files]\n\"~/.A\" = \"copy\"\n\"~/.a\" = \"copy\"\n",
        Code::Declaration(DeclarationCode::DestinationClash),
        "\"~/.a\"",
    );
    refused(
        "[files]\n\"~/.a\" = \"copy\"\n[environments.e.files]\n\"~/.A\" = \"copy\"\n",
        Code::Declaration(DeclarationCode::DestinationClash),
        "\"~/.A\"",
    );
    // The same spelling in two layers is an override, and two environments
    // that are never layers of one another do not meet.
    assert!(
        codes("[files]\n\"~/.a\" = \"copy\"\n[environments.e.files]\n\"~/.a\" = \"block\"\n")
            .is_empty()
    );
    assert!(codes("[environments.e.files]\n\"~/.a\" = \"copy\"\n[environments.f.files]\n\"~/.A\" = \"copy\"\n").is_empty());
    assert_eq!(
        codes(
            "[environments.e.files]\n\"~/.a\" = \"copy\"\n[environments.f.files]\n\"~/.A\" = \"copy\"\n[environments.g]\nextends = [\"e\", \"f\"]\n"
        ),
        [Code::Declaration(DeclarationCode::DestinationClash)]
    );
}

// claim: MAN-12
#[test]
fn url_parts() {
    let tool = |table: &str| format!("[tools]\nf = {{ url = {{ {table} }} }}\n");
    // Case-equal paths, and one inside another, cannot share one tree.
    let diagnostic = refused(
        &tool("\"Fonts\" = \"https://h.example/a\", \"fonts\" = \"https://h.example/b\""),
        Code::Declaration(DeclarationCode::DestinationClash),
        "\"fonts\"",
    );
    assert_eq!(
        diagnostic.help.as_deref(),
        Some("give each part a path of its own, beside the others")
    );
    refused(
        &tool("\"fonts\" = \"https://h.example/a\", \"FONTS/x.ttf\" = \"https://h.example/b\""),
        Code::Declaration(DeclarationCode::DestinationClash),
        "\"FONTS/x.ttf\"",
    );
    // An empty table, a path that is not one, a URL that is not `https`.
    refused(
        "[tools]\nf = { url = {} }\n",
        Code::File(FileCode::WrongType),
        "{}",
    );
    refused(
        &tool("\"../a\" = \"https://h.example/a\""),
        Code::File(FileCode::InvalidPath),
        "\"../a\"",
    );
    refused(
        &tool("\"a\" = \"http://h.example/a\""),
        Code::File(FileCode::UnknownSource),
        "\"http://h.example/a\"",
    );
    // `asset` has no place on a `url:` tool, made of parts or not.
    refused(
        "[tools]\nf = { url = { a = \"https://h.example/a\" }, asset = \"a\" }\n",
        Code::File(FileCode::KeyNotForSource),
        "asset",
    );
    // Siblings, a name that only starts like another, `bin` and `glibc`.
    assert!(
        codes(&tool(
            "\"fonts\" = \"https://h.example/a\", \"fonts-extra\" = \"https://h.example/b\", \"x/a\" = \"https://h.example/c\", \"x/b\" = \"https://h.example/d\""
        ))
        .is_empty()
    );
    assert!(
        codes(
            "[tools]\nf = { url = { a = \"https://h.example/a\" }, bin = [], glibc = \"2.28\" }\n"
        )
        .is_empty()
    );
}

#[test]
fn every_error_is_collected_and_sorted_by_position() {
    let text = "[home]\nkeep = 1\n[tools]\nA = \"conda:a\"\nb = \"npm:b\"\n[env]\nPATH = \"x\"\n";
    let found = diagnostics(text);
    assert_eq!(
        found
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>(),
        [
            Code::File(FileCode::UnknownKey),
            Code::File(FileCode::InvalidName),
            Code::File(FileCode::UnknownSource),
            Code::Declaration(DeclarationCode::PathInEnv)
        ]
    );
    let starts: Vec<_> = found
        .iter()
        .map(|diagnostic| diagnostic.primary.unwrap().start)
        .collect();
    assert!(starts.is_sorted());
}

/// `inputs` (#795): workspace globs, destination globs, `{ env }`, `{ tool }`,
/// `{ hook }`, and `{ dest }` in `hook.env`; legacy `watch` is refused as `E0102`.
#[test]
fn hook_inputs_surface() {
    assert!(
        codes(
            "[tools]\nbat = \"github:sharkdp/bat\"\n[env]\nEDITOR = \"hx\"\n[hooks]\na = \"a.sh\"\nb = { run = \"b.sh\", env = { F = { dest = \"~/.config/a\" } }, inputs = [\"inputs/*.json\", \"frag/**\", \".env\", \"~/.config/app/**\", \"/etc/app.conf\", { env = \"EDITOR\" }, { tool = \"bat\" }, { tool = \"bat\", path = \"share/**\" }, { hook = \"a\" }] }\n"
        )
        .is_empty()
    );
    assert!(codes("[hooks]\nh = { run = \"h.sh\", inputs = [] }\n").is_empty());
    assert!(codes("[environments.e.hooks]\nh = { run = \"h.sh\", inputs = [\"x\"] }\n").is_empty());
    // Legacy `watch` is refused as an unknown key (`E0102`).
    refused(
        "[hooks]\nh = { run = \"h.sh\", watch = [\"x\"] }\n",
        Code::File(FileCode::UnknownKey),
        "watch",
    );
    // Malformed destination and workspace globs (`E0107`).
    refused(
        "[hooks]\nh = { run = \"h.sh\", inputs = [\"/\"] }\n",
        Code::File(FileCode::InvalidGlob),
        "\"/\"",
    );
    refused(
        "[hooks]\nh = { run = \"h.sh\", inputs = [\"~\"] }\n",
        Code::File(FileCode::InvalidGlob),
        "\"~\"",
    );
    refused(
        "[hooks]\nh = { run = \"h.sh\", inputs = [\"~/\"] }\n",
        Code::File(FileCode::InvalidGlob),
        "\"~/\"",
    );
    refused(
        "[hooks]\nh = { run = \"h.sh\", inputs = [\"a/../b\"] }\n",
        Code::File(FileCode::InvalidGlob),
        "\"a/../b\"",
    );
    refused(
        "[hooks]\nh = { run = \"h.sh\", inputs = [\"\"] }\n",
        Code::File(FileCode::InvalidGlob),
        "\"\"",
    );
    refused(
        "[hooks]\nh = { run = \"h.sh\", inputs = [\".git/HEAD\"] }\n",
        Code::File(FileCode::InvalidGlob),
        "\".git/HEAD\"",
    );
    refused(
        "[hooks]\nh = { run = \"h.sh\", inputs = [\"a**/b\"] }\n",
        Code::File(FileCode::InvalidGlob),
        "\"a**/b\"",
    );
    refused(
        "[hooks]\nh = { run = \"h.sh\", inputs = [\"~/.config/a**/b\"] }\n",
        Code::File(FileCode::InvalidGlob),
        "\"~/.config/a**/b\"",
    );
    refused(
        "[hooks]\nh = { run = \"h.sh\", inputs = [1] }\n",
        Code::File(FileCode::WrongType),
        "1",
    );
    // Invalid `{ env }` name (including `PATH`) -> `E0105`; unbound `{ env }` -> `E0132`.
    refused(
        "[hooks]\nh = { run = \"h.sh\", inputs = [{ env = \"PATH\" }] }\n",
        Code::File(FileCode::InvalidName),
        "\"PATH\"",
    );
    refused(
        "[hooks]\nh = { run = \"h.sh\", inputs = [{ env = \"MISSING_VAR\" }] }\n",
        Code::Declaration(DeclarationCode::UnboundHookInput),
        "{ env = \"MISSING_VAR\" }",
    );
    // `{ env }` bound only in another environment or in this hook's own `env` is valid.
    assert!(
        codes(
            "[environments.work.env]\nMODE = \"corp\"\n[hooks]\nh = { run = \"h.sh\", inputs = [{ env = \"MODE\" }] }\n"
        )
        .is_empty()
    );
    assert!(
        codes(
            "[hooks]\nh = { run = \"h.sh\", env = { LOCAL = \"1\" }, inputs = [{ env = \"LOCAL\" }] }\n"
        )
        .is_empty()
    );
    // Unknown tool in `inputs` -> `E0121`.
    refused(
        "[hooks]\nh = { run = \"h.sh\", inputs = [{ tool = \"nope\" }] }\n",
        Code::Declaration(DeclarationCode::UnknownTool),
        "\"nope\"",
    );
    // Invalid `{ dest }` path in `hook.env` -> `E0106`.
    refused(
        "[hooks]\nh = { run = \"h.sh\", env = { F = { dest = \"relative/path\" } } }\n",
        Code::File(FileCode::InvalidPath),
        "\"relative/path\"",
    );
    // A `.git` below a wildcard is not reached either, and is not an error.
    assert!(codes("[hooks]\nh = { run = \"h.sh\", inputs = [\"*/.git/x\"] }\n").is_empty());
}

#[test]
fn codes_are_stable_numbers() {
    let numbers: Vec<u16> = Code::ALL.iter().map(|code| code.number()).collect();
    assert!(numbers.is_sorted_by(|a, b| a < b), "ascending and unique");
    assert_eq!(Code::File(FileCode::UnknownKey).to_string(), "E0102");
    assert_eq!(
        Code::Declaration(DeclarationCode::HomeOnlyTable).to_string(),
        "W0130"
    );
    assert_eq!(
        Code::Declaration(DeclarationCode::UnmatchedHomeDirectory).to_string(),
        "W0131"
    );
    assert_eq!(
        Code::Declaration(DeclarationCode::UnboundHookInput).to_string(),
        "E0132"
    );
    assert_eq!(
        Code::Declaration(DeclarationCode::HookCycle).to_string(),
        "E0133"
    );
    assert_eq!(Code::Deploy(DeployCode::ForeignObject).to_string(), "E0501");
    assert_eq!(
        Code::Deploy(DeployCode::KeptUnexpected).to_string(),
        "W0510"
    );
    assert_eq!(
        Code::Deploy(DeployCode::NoAtomicExchange).to_string(),
        "W0511"
    );
    assert_eq!(Code::Deploy(DeployCode::KeptDisplaced).to_string(), "W0512");
    assert_eq!(Code::Deploy(DeployCode::NoInterpreter).to_string(), "E0513");
    for code in Code::READER {
        assert!(Code::ALL.contains(code));
        assert_eq!(code.severity(), Severity::Error);
        assert!((101..=133).contains(&code.number()));
    }
}

/// `bin` names a directory: a destination, so what is not one is `E0106`
/// and what is not a string `E0103`, in `[home]` and in an environment.
// claim: MAN-13
#[test]
fn bin_directory_is_a_destination() {
    for table in ["[home]", "[environments.remote]"] {
        for good in ["~/bin", "/usr/local/bin", "~/.local/bin"] {
            assert_eq!(codes(&format!("{table}\nbin = \"{good}\"\n")), [], "{good}");
        }
        for bad in ["bin", "~", "/", "~/bin/", "/a/../b", "~/./b", "~//b", ""] {
            let text = format!("{table}\nbin = \"{bad}\"\n");
            refused(
                &text,
                Code::File(FileCode::InvalidPath),
                &format!("\"{bad}\""),
            );
        }
        refused(
            &format!("{table}\nbin = 1\n"),
            Code::File(FileCode::WrongType),
            "1",
        );
        refused(
            &format!("{table}\nbin = [\"~/bin\"]\n"),
            Code::File(FileCode::WrongType),
            "[\"~/bin\"]",
        );
    }
}
