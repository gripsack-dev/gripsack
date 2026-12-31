//! Spec: docs/spec/manifest.md
//!
//! Shared by the reader's tests: reading a text, a compact exact rendering of
//! a report, and a small deterministic generator for the property tests.
#![allow(dead_code, reason = "each test target uses a different subset")]

use gripsack_manifest::diag::{Code, Diagnostic, Report, Sources, Span};
use gripsack_manifest::model::Manifest;
use gripsack_manifest::spec::{self, SpecDigest};

pub const NAME: &str = "gripsack.toml";

pub fn read(text: &str) -> Result<Manifest, Report> {
    let mut sources = Sources::new();
    gripsack_manifest::read(sources.add(NAME, text), text)
}

pub fn must_read(text: &str) -> Manifest {
    read(text).unwrap_or_else(|report| panic!("{text}\ndoes not read:\n{}", render(text, &report)))
}

pub fn diagnostics(text: &str) -> Vec<Diagnostic> {
    match read(text) {
        Ok(_) => Vec::new(),
        Err(report) => report.diagnostics().to_vec(),
    }
}

pub fn codes(text: &str) -> Vec<Code> {
    diagnostics(text)
        .iter()
        .map(|diagnostic| diagnostic.code)
        .collect()
}

/// The spec digest of the first declaration of `name`.
pub fn digest(manifest: &Manifest, name: &str) -> SpecDigest {
    let declared = manifest.declared();
    let declaration = declared
        .iter()
        .find(|declaration| declaration.name.as_str() == name)
        .unwrap();
    spec::digest(manifest, declaration)
}

/// The text a span covers.
pub fn covered(text: &str, span: Span) -> &str {
    &text[span.start as usize..span.end as usize]
}

/// Asserts that reading `text` reports exactly one diagnostic, with `code`,
/// at the text `at`, and returns it.
pub fn refused(text: &str, code: Code, at: &str) -> Diagnostic {
    let found = diagnostics(text);
    assert_eq!(
        found.len(),
        1,
        "one diagnostic for:\n{text}\nfound: {found:#?}"
    );
    let diagnostic = found.into_iter().next().unwrap();
    assert_eq!(diagnostic.code, code, "{text}\n{diagnostic:#?}");
    let span = diagnostic
        .primary
        .expect("a diagnostic of the reader has a span");
    assert_eq!(covered(text, span), at, "{text}\n{diagnostic:#?}");
    diagnostic
}

/// Every field of every diagnostic, one per line, with positions as
/// `LINE:COLUMN` and the text each span covers.
pub fn render(text: &str, report: &Report) -> String {
    let mut sources = Sources::new();
    let file = sources.add(NAME, text);
    let place = |span: Span| {
        let start = sources.position(file, span.start).unwrap();
        let end = sources.position(file, span.end).unwrap();
        format!(
            "{}:{}..{}:{} `{}`",
            start.line,
            start.column,
            end.line,
            end.column,
            covered(text, span)
        )
    };
    let mut out = String::new();
    for diagnostic in report.diagnostics() {
        out.push_str(&format!(
            "error[{}]: {}\n",
            diagnostic.code, diagnostic.message
        ));
        if let Some(span) = diagnostic.primary {
            out.push_str(&format!(" --> {}\n", place(span)));
        }
        for (span, label) in &diagnostic.labels {
            out.push_str(&format!("  |  {}: {label}\n", place(*span)));
        }
        for note in &diagnostic.notes {
            out.push_str(&format!("  = note: {note}\n"));
        }
        if let Some(help) = &diagnostic.help {
            out.push_str(&format!("  = help: {help}\n"));
        }
    }
    out
}

/// xorshift64*: deterministic, no dependency.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.max(1))
    }

    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }

    pub fn chance(&mut self, one_in: usize) -> bool {
        self.below(one_in) == 0
    }
}
