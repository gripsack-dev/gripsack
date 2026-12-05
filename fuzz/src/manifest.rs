//! Spec: docs/spec/manifest.md

//! The `gripsack.toml` reader over arbitrary bytes (`MAN-7`, D-0041). It
//! returns on every input: a manifest, or a report that is not empty and
//! whose spans lie inside the text.

use gripsack_manifest::diag::Sources;

pub fn exercise(input: &[u8]) {
    let Ok(text) = std::str::from_utf8(input) else {
        return;
    };
    let mut sources = Sources::new();
    let Err(report) = gripsack_manifest::read(sources.add("gripsack.toml", text), text) else {
        return;
    };
    assert!(!report.diagnostics().is_empty());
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
        }
    }
}
