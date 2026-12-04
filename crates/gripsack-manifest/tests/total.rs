//! Spec: docs/spec/manifest.md
//!
//! `read` returns on every input: a manifest, or a report that is not empty
//! and whose spans lie inside the text.

mod support;

use gripsack_manifest::diag::Report;
use support::Rng;

fn check(text: &str) {
    let Err(report) = support::read(text) else {
        return;
    };
    well_formed(text, &report);
}

fn well_formed(text: &str, report: &Report) {
    assert!(!report.diagnostics().is_empty());
    let mut last = None;
    for diagnostic in report.diagnostics() {
        assert!(!diagnostic.message.is_empty());
        let spans = diagnostic
            .primary
            .iter()
            .chain(diagnostic.labels.iter().map(|(span, _)| span));
        for span in spans {
            assert!(
                span.start <= span.end && span.end as usize <= text.len(),
                "{span:?} in {} bytes",
                text.len()
            );
            assert!(
                text.is_char_boundary(span.start as usize)
                    && text.is_char_boundary(span.end as usize)
            );
        }
        assert!(last <= Some(diagnostic.primary), "sorted by position");
        last = Some(diagnostic.primary);
    }
}

fn corpus() -> Vec<String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut texts = Vec::new();
    for directory in ["ok", "errors"] {
        for entry in std::fs::read_dir(root.join(directory)).unwrap() {
            let path = entry.unwrap().path();
            if path
                .extension()
                .is_some_and(|extension| extension == "toml")
            {
                texts.push(std::fs::read_to_string(path).unwrap());
            }
        }
    }
    texts.sort();
    texts
}

// claim: MAN-7
#[test]
fn arbitrary_bytes() {
    let mut rng = Rng::new(0x6d61_6e37);

    // Bytes, read as text the way a file that is not UTF-8 never gets here.
    for _ in 0..3000 {
        let bytes: Vec<u8> = (0..rng.below(200)).map(|_| rng.next() as u8).collect();
        check(&String::from_utf8_lossy(&bytes));
    }

    // Soup of the tokens a manifest is made of.
    const TOKENS: &[&str] = &[
        "[",
        "]",
        "[[",
        "]]",
        "{",
        "}",
        "=",
        ",",
        ".",
        "\n",
        " ",
        "\"",
        "'",
        "#",
        "\\",
        "@",
        ":",
        "/",
        "~/",
        "*",
        "**",
        "tools",
        "env",
        "files",
        "hooks",
        "home",
        "defaults",
        "mirrors",
        "environments",
        "extends",
        "schema",
        "github",
        "conda",
        "git",
        "url",
        "path",
        "version",
        "asset",
        "host",
        "bin",
        "with",
        "channels",
        "glibc",
        "link",
        "copy",
        "block",
        "tool",
        "run",
        "exclude",
        "keep_generations",
        "libc",
        "PATH",
        "default",
        "\"github:o/r@1\"",
        "\"conda:p\"",
        "\"https://h.example/\"",
        "\"~/.x\"",
        "1",
        "-1",
        "1.5",
        "true",
        "1979-05-27",
        "\u{0}",
        "é",
        "\u{1F600}",
        "0x10",
        "99999999999999999999",
    ];
    for _ in 0..6000 {
        let text: String = (0..rng.below(60)).map(|_| *rng.pick(TOKENS)).collect();
        check(&text);
    }

    // Every example and every error fixture, damaged.
    for original in corpus() {
        let characters: Vec<char> = original.chars().collect();
        for _ in 0..400 {
            let mut damaged = characters.clone();
            for _ in 0..1 + rng.below(4) {
                if damaged.is_empty() {
                    break;
                }
                let at = rng.below(damaged.len());
                match rng.below(4) {
                    0 => {
                        damaged.remove(at);
                    }
                    1 => damaged.insert(
                        at,
                        *rng.pick(&[
                            '"', '[', ']', '{', '}', '=', '\n', '@', ':', '/', '~', 'é', '\0',
                        ]),
                    ),
                    2 => {
                        let other = rng.below(damaged.len());
                        damaged.swap(at, other);
                    }
                    _ => damaged.truncate(at),
                }
            }
            check(&damaged.into_iter().collect::<String>());
        }
    }
}

#[test]
fn deep_nesting_is_refused_not_overflowed() {
    for depth in [10, 100, 1000, 100_000] {
        check(&format!("a = {}{}\n", "[".repeat(depth), "]".repeat(depth)));
        check(&format!(
            "a = {}1{}\n",
            "{ b = ".repeat(depth),
            " }".repeat(depth)
        ));
        check(&format!("[{}]\n", vec!["a"; depth].join(".")));
        check(&format!(
            "[tools]\nt = {{ conda = \"t\", bin = {}{} }}\n",
            "[".repeat(depth),
            "]".repeat(depth)
        ));
    }
}

#[test]
fn large_inputs_read() {
    let mut text = String::from("[tools]\n");
    for index in 0..20_000 {
        text.push_str(&format!(
            "tool-{index} = \"github:owner/repo-{index}@1.{index}\"\n"
        ));
    }
    assert_eq!(support::must_read(&text).tools().len(), 20_000);
}
