//! Spec: docs/spec/cli.md
//!
//! Colour for terminal output. The binary decides (a terminal, no `NO_COLOR`);
//! piped output is plain. Diagnostic rendering with
//! `annotate-snippets` arrives with the manifest reader (docs/spec/cli.md).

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
