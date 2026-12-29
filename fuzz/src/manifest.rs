//! Spec: docs/spec/manifest.md

//! The `gripsack.toml` reader and line-splicing editor over arbitrary bytes
//! (`MAN-7`, `EDIT-2`, D-0041). It returns on every input: a manifest, or a
//! report that is not empty and whose spans lie inside the text.

use gripsack_manifest::diag::Sources;
use gripsack_manifest::edit;
use std::collections::BTreeMap;

pub fn exercise(input: &[u8]) {
    let Ok(text) = std::str::from_utf8(input) else {
        return;
    };
    let mut sources = Sources::new();
    let file = sources.add("gripsack.toml", text);
    let manifest = match gripsack_manifest::read(file, text) {
        Ok(m) => m,
        Err(report) => {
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
            return;
        }
    };
    // Exercise `add_tools` and `remove_tools` on every valid manifest (`EDIT-2`).
    if let Ok(spec) = edit::parse_spec("github:acme/fuzztool", None)
        && manifest.tool(&spec.name).is_none()
        && let Ok(added) = edit::add_tools(file, text, None, &[spec])
    {
        let added_file = sources.add("gripsack.toml", added.text.as_str());
        assert!(gripsack_manifest::read(added_file, &added.text).is_ok());
        let _ = edit::remove_tools(
            added_file,
            &added.text,
            &["fuzztool"],
            &BTreeMap::new(),
            &BTreeMap::new(),
        );
    }
}
