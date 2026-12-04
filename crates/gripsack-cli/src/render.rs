//! Spec: docs/spec/cli.md
//!
//! Colour for terminal output, and diagnostics as text and as JSON. The
//! binary decides the colour (a terminal, no `NO_COLOR`); piped output is
//! plain. Text and JSON come from the same `Diagnostic`. The text is written
//! by hand in the fixed shape of docs/spec/cli.md until `annotate-snippets`
//! takes over with #474.

use gripsack_manifest::diag::{Diagnostic, Severity, Sources, Span};
use owo_colors::OwoColorize;

#[derive(Debug, Clone, Copy, Default)]
pub struct Palette {
    pub enabled: bool,
}

impl Palette {
    /// The binary decides whether colour is on (terminal, `NO_COLOR`) and
    /// passes it in; this crate does no I/O.
    pub fn new(enabled: bool) -> Self {
        Palette { enabled }
    }

    #[cfg(test)]
    pub fn plain() -> Self {
        Palette::default()
    }

    /// Styling helpers: colors follow the terminal (main.rs doc) —
    /// piped output is plain. Every ad-hoc `.green()` at a call site
    /// was a leak of that contract; these make the gate structural.
    pub fn good(&self, text: &str) -> String {
        self.style(text, |t| t.green().bold().to_string())
    }

    pub fn warn(&self, text: &str) -> String {
        self.style(text, |t| t.yellow().bold().to_string())
    }

    pub fn bold(&self, text: &str) -> String {
        self.style(text, |t| t.bold().to_string())
    }

    pub fn cyan(&self, text: &str) -> String {
        self.style(text, |t| t.cyan().to_string())
    }

    pub fn dim(&self, text: &str) -> String {
        self.style(text, |t| t.dimmed().to_string())
    }

    pub fn error(&self, text: &str) -> String {
        self.style(text, |t| t.red().bold().to_string())
    }

    fn style(&self, text: &str, styled: impl FnOnce(&str) -> String) -> String {
        if self.enabled {
            styled(text)
        } else {
            text.to_string()
        }
    }
}

/// One diagnostic as text: the headline, where it is, the source line with the
/// span underlined, each label the same way, the notes and the help line.
pub fn text(diagnostic: &Diagnostic, sources: &Sources, palette: Palette) -> String {
    let headline = match diagnostic.severity() {
        Severity::Error => palette.error(&format!("error[{}]", diagnostic.code)),
        Severity::Warning => palette.warn(&format!("warning[{}]", diagnostic.code)),
    };
    let mut out = format!("{headline}: {}\n", palette.bold(&diagnostic.message));
    // The gutter is as wide as the widest line number shown.
    let spans = diagnostic
        .primary
        .iter()
        .chain(diagnostic.labels.iter().map(|(span, _)| span));
    let width = spans
        .filter_map(|span| sources.position(span.file, span.start))
        .map(|position| position.line.to_string().len())
        .max()
        .unwrap_or(1);
    let pad = " ".repeat(width);
    if let Some(span) = diagnostic.primary {
        snippet(&mut out, sources, span, '^', "", &pad, palette);
    }
    for (span, label) in &diagnostic.labels {
        snippet(&mut out, sources, *span, '-', label, &pad, palette);
    }
    for note in &diagnostic.notes {
        out.push_str(&format!("{pad} {} note: {note}", palette.cyan("=")));
        out.push('\n');
    }
    if let Some(help) = &diagnostic.help {
        out.push_str(&format!("{pad} {} help: {help}", palette.cyan("=")));
        out.push('\n');
    }
    out
}

/// ` --> file:line:column`, the line, and the span underlined with `mark`.
fn snippet(
    out: &mut String,
    sources: &Sources,
    span: Span,
    mark: char,
    label: &str,
    pad: &str,
    palette: Palette,
) {
    let (Some(start), Some(line), Some(name)) = (
        sources.position(span.file, span.start),
        sources.line(span.file, span.start),
        sources.name(span.file),
    ) else {
        return;
    };
    // A span that runs past its first line is underlined to the end of it.
    let length = line.chars().count();
    let from = usize::try_from(start.column).unwrap_or(1).saturating_sub(1);
    let end = sources
        .position(span.file, span.end)
        .filter(|end| end.line == start.line)
        .map_or(length, |end| {
            usize::try_from(end.column).unwrap_or(1).saturating_sub(1)
        });
    let marks = mark.to_string().repeat(end.saturating_sub(from).max(1));
    let bar = palette.cyan("|");
    let number = start.line.to_string();
    let gutter = pad.len().saturating_sub(number.len());
    let underline = if label.is_empty() {
        marks
    } else {
        format!("{marks} {label}")
    };
    out.push_str(&format!(
        "{pad}{} {name}:{}:{}",
        palette.cyan("-->"),
        start.line,
        start.column
    ));
    out.push('\n');
    out.push_str(&format!("{pad} {bar}"));
    out.push('\n');
    out.push_str(&format!(
        "{}{} {bar} {line}",
        " ".repeat(gutter),
        palette.cyan(&number)
    ));
    out.push('\n');
    out.push_str(&format!(
        "{pad} {bar} {}{}",
        " ".repeat(from),
        match mark {
            '^' => palette.error(&underline),
            _ => palette.cyan(&underline),
        }
    ));
    out.push('\n');
}

/// The diagnostics as the one JSON object of `--json`.
pub fn json(diagnostics: &[Diagnostic], sources: &Sources) -> String {
    let mut out = String::from("{\"diagnostics\":[");
    for (index, diagnostic) in diagnostics.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        let severity = match diagnostic.severity() {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        out.push_str(&format!(
            "{{\"code\":\"{}\",\"severity\":\"{severity}\",\"message\":{}",
            diagnostic.code,
            quoted(&diagnostic.message)
        ));
        let place = diagnostic.primary.and_then(|span| {
            Some((
                span,
                sources.name(span.file)?,
                sources.position(span.file, span.start)?,
            ))
        });
        match place {
            Some((span, name, position)) => {
                out.push_str(&format!(
                    ",\"file\":{},\"start\":{},\"end\":{},\"line\":{},\"column\":{}",
                    quoted(name),
                    span.start,
                    span.end,
                    position.line,
                    position.column
                ));
            }
            None => out.push_str(
                ",\"file\":null,\"start\":null,\"end\":null,\"line\":null,\"column\":null",
            ),
        }
        let notes: Vec<String> = diagnostic.notes.iter().map(|note| quoted(note)).collect();
        let help = diagnostic.help.as_deref().map_or("null".to_owned(), quoted);
        out.push_str(&format!(
            ",\"notes\":[{}],\"help\":{help}}}",
            notes.join(",")
        ));
    }
    out.push_str("]}");
    out
}

/// A JSON string.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if u32::from(control) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", u32::from(control)));
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use gripsack_manifest::diag::Code;

    fn report(text: &str) -> (Vec<Diagnostic>, Sources) {
        let mut sources = Sources::new();
        let file = sources.add("gripsack.toml", text);
        let report = gripsack_manifest::read(file, text).expect_err("the text has an error");
        (report.diagnostics().to_vec(), sources)
    }

    #[test]
    fn text_has_the_fixed_shape() {
        let (diagnostics, sources) = report("[tools]\nfish = \"npm:fish\"\n\n[home]\nkeep = 1\n");
        let rendered: Vec<String> = diagnostics
            .iter()
            .map(|diagnostic| text(diagnostic, &sources, Palette::plain()))
            .collect();
        assert_eq!(
            rendered,
            [
                "error[E0104]: unknown source `npm:`\n \
                 --> gripsack.toml:2:8\n  \
                 |\n\
                 2 | fish = \"npm:fish\"\n  \
                 |        ^^^^^^^^^^\n  \
                 = help: write \"KIND:LOCATION\" or \"KIND:LOCATION@VERSION\"; the sources are `github:`, `conda:`, `git:`, `url:` and `path:`\n",
                "error[E0102]: unknown key `keep` in `[home]`\n \
                 --> gripsack.toml:5:1\n  \
                 |\n\
                 5 | keep = 1\n  \
                 | ^^^^\n  \
                 = help: `[home]` takes `keep_generations` and `exclude`\n",
            ]
        );
    }

    #[test]
    fn a_label_is_a_second_snippet_and_the_gutter_fits_the_widest_line() {
        let filler = "\n".repeat(8);
        let source =
            format!("[tools]\na = \"conda:a\"\n{filler}[environments.e.tools]\na = \"conda:b\"\n");
        let (diagnostics, sources) = report(&source);
        assert_eq!(
            text(&diagnostics[0], &sources, Palette::plain()),
            "error[E0120]: the tool name `a` is used twice\n  \
             --> gripsack.toml:12:1\n   \
             |\n\
             12 | a = \"conda:b\"\n   \
             | ^\n  \
             --> gripsack.toml:2:1\n   \
             |\n \
             2 | a = \"conda:a\"\n   \
             | - first declared here\n   \
             = note: tool names are unique in the file, across the default and every environment; this one is in `[environments.e.tools]`\n   \
             = help: give one of the two another name\n"
        );
    }

    #[test]
    fn a_span_at_the_end_of_the_text_and_one_over_several_lines_render() {
        let (diagnostics, sources) = report("[tools");
        let rendered = text(&diagnostics[0], &sources, Palette::plain());
        assert!(rendered.starts_with("error[E0101]: "), "{rendered}");
        assert!(rendered.contains(" --> gripsack.toml:1:7\n"), "{rendered}");
        assert!(rendered.contains("1 | [tools\n  |       ^\n"), "{rendered}");

        let (diagnostics, sources) = report("[tools]\nt = {\n}\n");
        let rendered = text(&diagnostics[0], &sources, Palette::plain());
        assert!(rendered.contains(" --> gripsack.toml:2:"), "{rendered}");
    }

    #[test]
    fn json_has_the_keys_of_the_spec() {
        let (diagnostics, sources) = report("[env]\n\"a\\\"b\" = \"1\"\n");
        assert_eq!(
            json(&diagnostics, &sources),
            "{\"diagnostics\":[{\"code\":\"E0105\",\"severity\":\"error\",\
             \"message\":\"`a\\\"b` is not a valid variable name: only letters, digits and `_` are allowed\",\
             \"file\":\"gripsack.toml\",\"start\":6,\"end\":12,\"line\":2,\"column\":1,\
             \"notes\":[],\"help\":null}]}"
        );
        assert_eq!(json(&[], &sources), "{\"diagnostics\":[]}");
        let bare = Diagnostic::new(Code::NoWorkspace, "tab\there\u{1}").note("n");
        assert_eq!(
            json(&[bare], &sources),
            "{\"diagnostics\":[{\"code\":\"E0404\",\"severity\":\"error\",\"message\":\"tab\\there\\u0001\",\
             \"file\":null,\"start\":null,\"end\":null,\"line\":null,\"column\":null,\"notes\":[\"n\"],\"help\":null}]}"
        );
    }
}
