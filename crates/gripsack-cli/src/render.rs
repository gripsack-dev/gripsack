//! Spec: docs/spec/cli.md
//!
//! Colour for terminal output, and diagnostics as text and as JSON. The
//! binary decides the colour (a terminal, no `NO_COLOR`); piped output is
//! plain. Text and JSON come from the same `Diagnostic`. The text is laid
//! out by `annotate-snippets`, the renderer rustc uses, in the fixed shape
//! of docs/spec/cli.md.

use annotate_snippets::{AnnotationKind, Group, Level, Renderer, Snippet};
use gripsack_manifest::diag::{Diagnostic, FileId, Severity, Sources, Span};
use owo_colors::OwoColorize;

/// Whether text for a stream is coloured.
#[derive(Debug, Clone, Copy, Default)]
pub struct Palette {
    /// Colour is on: the stream is a terminal and `NO_COLOR` is unset.
    pub enabled: bool,
}

impl Palette {
    /// The binary decides whether colour is on (terminal, `NO_COLOR`) and
    /// passes it in; this crate does no I/O.
    pub fn new(enabled: bool) -> Self {
        Palette { enabled }
    }

    /// No colour, as on a pipe.
    #[cfg(test)]
    pub fn plain() -> Self {
        Palette::default()
    }

    /// Something done: green and bold.
    pub fn good(&self, text: &str) -> String {
        self.style(text, |t| t.green().bold().to_string())
    }

    /// Something to look at: yellow and bold.
    pub fn warn(&self, text: &str) -> String {
        self.style(text, |t| t.yellow().bold().to_string())
    }

    /// A name: bold.
    pub fn bold(&self, text: &str) -> String {
        self.style(text, |t| t.bold().to_string())
    }

    /// A detail: cyan.
    pub fn cyan(&self, text: &str) -> String {
        self.style(text, |t| t.cyan().to_string())
    }

    /// What matters less: dimmed.
    pub fn dim(&self, text: &str) -> String {
        self.style(text, |t| t.dimmed().to_string())
    }

    /// A failure: red and bold.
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

/// The files the spans of `diagnostic` point into, the primary's first and
/// each once.
fn files(diagnostic: &Diagnostic) -> Vec<FileId> {
    let mut files: Vec<FileId> = Vec::new();
    let spans = diagnostic
        .primary
        .iter()
        .chain(diagnostic.labels.iter().map(|(span, _)| span));
    for span in spans {
        if !files.contains(&span.file) {
            files.push(span.file);
        }
    }
    files
}

/// The excerpt of one file: the primary span under carets when it is in
/// this file, and each label of the file under dashes with its text.
fn snippet<'a>(
    diagnostic: &'a Diagnostic,
    sources: &'a Sources,
    file: FileId,
) -> Option<Snippet<'a, annotate_snippets::Annotation<'a>>> {
    let within = |span: &Span| span.file == file;
    let mut excerpt = Snippet::source(sources.text(file)?).path(sources.name(file)?);
    if let Some(range) = diagnostic
        .primary
        .filter(within)
        .and_then(|span| sources.range(span))
    {
        excerpt = excerpt.annotation(AnnotationKind::Primary.span(range));
    }
    for (span, label) in &diagnostic.labels {
        if let Some(range) = Some(*span)
            .filter(within)
            .and_then(|span| sources.range(span))
        {
            excerpt = excerpt.annotation(AnnotationKind::Context.span(range).label(label));
        }
    }
    Some(excerpt)
}

/// One diagnostic as text: `error[E0211]: message`, ` --> file:line:column`,
/// the source line with the span underlined and each label under its own
/// place, the `= note:` lines and the `= help:` line. A diagnostic without
/// a place is its headline, notes and help.
#[tauten::pure]
pub fn text(diagnostic: &Diagnostic, sources: &Sources, palette: Palette) -> String {
    let level = match diagnostic.severity() {
        Severity::Error => Level::ERROR,
        Severity::Warning => Level::WARNING,
    };
    let code = diagnostic.code.to_string();
    let mut group = Group::with_title(level.primary_title(&*diagnostic.message).id(&code));
    for file in files(diagnostic) {
        if let Some(excerpt) = snippet(diagnostic, sources, file) {
            group = group.element(excerpt);
        }
    }
    for note in &diagnostic.notes {
        group = group.element(Level::NOTE.message(&**note));
    }
    if let Some(help) = &diagnostic.help {
        group = group.element(Level::HELP.message(&**help));
    }
    let renderer = if palette.enabled {
        Renderer::styled()
    } else {
        Renderer::plain()
    };
    let mut out = renderer.render(&[group]);
    out.push('\n');
    out
}

/// The diagnostics as the one JSON object of `--json`.
pub fn json(diagnostics: &[Diagnostic], sources: &Sources) -> String {
    json_with(diagnostics, sources, &[])
}

/// The one JSON object of `--json`: the diagnostics, then the command's
/// result, each member a key and its value, already JSON.
#[tauten::pure]
pub fn json_with(
    diagnostics: &[Diagnostic],
    sources: &Sources,
    members: &[(&str, String)],
) -> String {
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
    out.push(']');
    for (key, value) in members {
        out.push_str(&format!(",{}:{value}", quoted(key)));
    }
    out.push('}');
    out
}

/// A JSON string.
#[tauten::pure]
pub fn quoted(text: &str) -> String {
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
    use gripsack_manifest::diag::{Code, DeclarationCode, FileCode, LockCode, Span, WorkspaceCode};

    fn report(text: &str) -> (Vec<Diagnostic>, Sources) {
        let mut sources = Sources::new();
        let file = sources.add("gripsack.toml", text);
        let report = gripsack_manifest::read(file, text).expect_err("the text has an error");
        (report.diagnostics().to_vec(), sources)
    }

    fn lines(lines: &[&str]) -> String {
        let mut text = lines.join("\n");
        text.push('\n');
        text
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
                lines(&[
                    "error[E0104]: unknown source `npm:`",
                    " --> gripsack.toml:2:8",
                    "  |",
                    "2 | fish = \"npm:fish\"",
                    "  |        ^^^^^^^^^^",
                    "  |",
                    "  = help: write \"KIND:LOCATION\" or \"KIND:LOCATION@VERSION\"; the sources are `github:`, `conda:`, `git:`, `url:`, `path:` and `editable:`",
                ]),
                lines(&[
                    "error[E0102]: unknown key `keep` in `[home]`",
                    " --> gripsack.toml:5:1",
                    "  |",
                    "5 | keep = 1",
                    "  | ^^^^",
                    "  |",
                    "  = help: `[home]` takes `keep_generations`, `exclude` and `bin`",
                ]),
            ]
        );
    }

    #[test]
    fn a_label_is_in_the_same_excerpt_and_the_gutter_fits_the_widest_line() {
        let filler = "\n".repeat(8);
        let source =
            format!("[tools]\na = \"conda:a\"\n{filler}[environments.e.tools]\na = \"conda:b\"\n");
        let mut sources = Sources::new();
        let file = sources.add("gripsack.toml", source.as_str());
        let at = |start: usize| Span {
            file,
            start: start as u32,
            end: start as u32 + 1,
        };
        let diagnostic = Diagnostic::new(
            Code::Declaration(DeclarationCode::UnknownTool),
            "the tool name `a` is used twice",
        )
        .at(at(source.rfind("a = ").unwrap()))
        .label(at(source.find("a = ").unwrap()), "first declared here")
        .help("use one name");
        assert_eq!(
            text(&diagnostic, &sources, Palette::plain()),
            lines(&[
                "error[E0121]: the tool name `a` is used twice",
                "  --> gripsack.toml:12:1",
                "   |",
                " 2 | a = \"conda:a\"",
                "   | - first declared here",
                "...",
                "12 | a = \"conda:b\"",
                "   | ^",
                "   |",
                "   = help: use one name",
            ])
        );
    }

    #[test]
    fn a_diagnostic_without_a_place_is_its_headline_notes_and_help() {
        let sources = Sources::new();
        let bare = Diagnostic::new(
            Code::Workspace(WorkspaceCode::NoWorkspace),
            "no workspace found",
        )
        .note("a note")
        .help("run `grip init`");
        assert_eq!(
            text(&bare, &sources, Palette::plain()),
            lines(&[
                "error[E0404]: no workspace found",
                " |",
                " = note: a note",
                " = help: run `grip init`",
            ])
        );
        let warning = Diagnostic::new(
            Code::Declaration(DeclarationCode::HomeOnlyTable),
            "`home/` is not deployed",
        );
        assert_eq!(
            text(&warning, &sources, Palette::plain()),
            "warning[W0130]: `home/` is not deployed\n"
        );
    }

    #[test]
    fn a_label_in_another_file_is_a_second_excerpt() {
        let mut sources = Sources::new();
        let file = sources.add("gripsack.toml", "[tools]\nrg = \"github:o/r\"\n");
        let lock = sources.add("gripsack.lock", "version = 2\n");
        let diagnostic = Diagnostic::new(
            Code::Lock(LockCode::LockNotSettled),
            "the lock is not settled",
        )
        .at(Span::new(file, 8..10))
        .label(Span::new(lock, 0..7), "no block for `rg`");
        assert_eq!(
            text(&diagnostic, &sources, Palette::plain()),
            lines(&[
                "error[E0220]: the lock is not settled",
                " --> gripsack.toml:2:1",
                "  |",
                "2 | rg = \"github:o/r\"",
                "  | ^^",
                "  |",
                " ::: gripsack.lock:1:1",
                "  |",
                "1 | version = 2",
                "  | ------- no block for `rg`",
            ])
        );
    }

    #[test]
    fn a_span_at_the_end_of_the_text_over_several_lines_or_outside_it_renders() {
        let (diagnostics, sources) = report("[tools");
        let rendered = text(&diagnostics[0], &sources, Palette::plain());
        assert!(rendered.starts_with("error[E0101]: "), "{rendered}");
        assert!(rendered.contains(" --> gripsack.toml:1:7\n"), "{rendered}");
        assert!(rendered.contains("1 | [tools\n  |       ^\n"), "{rendered}");

        let (diagnostics, sources) = report("[tools]\nt = {\n}\n");
        let rendered = text(&diagnostics[0], &sources, Palette::plain());
        assert!(rendered.contains(" --> gripsack.toml:2:"), "{rendered}");

        // A span past the end, inside a character, or of a text that was
        // never registered: no panic, and the headline is always there.
        let mut sources = Sources::new();
        let file = sources.add("gripsack.toml", "é = 1\n");
        for span in [
            Span::new(file, 1..1),
            Span::new(file, 90..99),
            Span {
                file,
                start: 5,
                end: 2,
            },
            Span::new(FileId(7), 0..1),
        ] {
            let rendered = text(
                &Diagnostic::new(Code::File(FileCode::TomlSyntax), "odd").at(span),
                &sources,
                Palette::plain(),
            );
            assert!(rendered.starts_with("error[E0101]: odd\n"), "{rendered}");
        }
    }

    #[test]
    fn colour_is_only_for_a_palette_that_has_it() {
        let (diagnostics, sources) = report("[tools]\nfish = \"npm:fish\"\n");
        let plain = text(&diagnostics[0], &sources, Palette::plain());
        let styled = text(&diagnostics[0], &sources, Palette::new(true));
        assert!(!plain.contains('\u{1b}'));
        assert!(styled.contains('\u{1b}'));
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
        let bare = Diagnostic::new(
            Code::Workspace(WorkspaceCode::NoWorkspace),
            "tab\there\u{1}",
        )
        .note("n");
        assert_eq!(
            json(&[bare], &sources),
            "{\"diagnostics\":[{\"code\":\"E0404\",\"severity\":\"error\",\"message\":\"tab\\there\\u0001\",\
             \"file\":null,\"start\":null,\"end\":null,\"line\":null,\"column\":null,\"notes\":[\"n\"],\"help\":null}]}"
        );
    }
}
