//! Spec: docs/spec/cli.md
//!
//! Where a command writes: the `Output` it is given. The binary builds it
//! from the two streams of the process and what it knows of them (a
//! terminal, `NO_COLOR`); a test builds it from two buffers. Nothing in this
//! crate prints any other way.
//!
//! Four kinds of text, each with its stream:
//!
//! - a result (`line`): stdout;
//! - what the command itself has to say (`say`): stderr, always;
//! - progress on the way to something else (`progress`): stderr, and only
//!   when it is a terminal or `--verbose` was given;
//! - diagnostics (`diagnostics`): text on stderr, or under `--json` one
//!   object on stdout, written by `finish`.

use crate::render::{self, Palette};
use gripsack_engine::port::Clock;
use gripsack_engine::progress::{Event, Progress};
use gripsack_manifest::diag::{Diagnostic, Sources};
use std::cell::RefCell;
use std::io::Write;

/// What the binary knows of the two streams.
#[derive(Debug, Clone, Copy, Default)]
pub struct Terminal {
    /// Standard output is a terminal.
    pub stdout: bool,
    /// Standard error is a terminal.
    pub stderr: bool,
    /// Colour is wanted on a terminal: `NO_COLOR` is unset or empty.
    pub colour: bool,
}

/// The sink of one command: the two streams, what is known of them, the
/// texts its diagnostics point into and the diagnostics it reported.
pub struct Output<'a> {
    stdout: &'a mut dyn Write,
    stderr: &'a mut dyn Write,
    pub(crate) live_tools: bool,
    terminal: Terminal,
    verbose: bool,
    json: bool,
    sources: Sources,
    reported: Vec<Diagnostic>,
    /// The result a command gives under `--json`, beside its diagnostics:
    /// a key of the object and its value, already JSON.
    members: Vec<(&'static str, String)>,
}

/// Writes `text` to `stream`. A stream that is closed takes nothing more:
/// the command still does its work and exits with its own status.
fn put(stream: &mut dyn Write, text: &str) {
    drop(stream.write_all(text.as_bytes()));
}

impl<'a> Output<'a> {
    /// An output over the two streams.
    pub fn new(stdout: &'a mut dyn Write, stderr: &'a mut dyn Write, terminal: Terminal) -> Self {
        Output {
            stdout,
            stderr,
            terminal,
            live_tools: false,
            verbose: false,
            json: false,
            sources: Sources::new(),
            reported: Vec::new(),
            members: Vec::new(),
        }
    }

    /// `--verbose`: progress is written also when stderr is not a terminal.
    pub fn set_verbose(&mut self, verbose: bool) {
        self.verbose = verbose;
    }

    /// `--json`: diagnostics are one object on stdout, and not text.
    pub fn set_json(&mut self, json: bool) {
        self.json = json;
    }

    /// Whether the result is the object of `--json`.
    pub fn json(&self) -> bool {
        self.json
    }

    /// Under `--json`, a member of the one object beside `diagnostics`:
    /// `value` is JSON. Nothing otherwise.
    pub fn member(&mut self, key: &'static str, value: String) {
        if self.json {
            self.members.push((key, value));
        }
    }

    /// Bind the observational sink to this command, separately from the
    /// sources the driver may register. A pipe sees each line immediately.
    pub(crate) fn observing<T>(
        &mut self,
        clock: &dyn Clock,
        run: impl FnOnce(Progress<'_>, &mut Sources) -> T,
    ) -> T {
        if !self.live_tools || self.json {
            return run(Progress::default(), &mut self.sources);
        }
        let palette = self.palette();
        let stderr = RefCell::new(&mut *self.stderr);
        let report = |event: Event<'_>| {
            let text = match event {
                Event::Resolved(line) => {
                    let Some(text) = crate::commands::lock::line(line, palette, false) else {
                        return;
                    };
                    text
                }
                Event::Ready(name) => format!("{} {name}\n", palette.good("       Ready")),
                Event::Elapsed {
                    subject,
                    phase,
                    time,
                } => format!(
                    "      Timing {subject}: {phase} {:.3} ms\n",
                    time.as_secs_f64() * 1000.0
                ),
                Event::Tally {
                    subject,
                    phase,
                    count,
                    time,
                } => {
                    let millis = time.as_secs_f64() * 1000.0;
                    if count == 0 {
                        format!("      Timing {subject}: {phase} {millis:.3} ms\n")
                    } else {
                        format!("      Timing {subject}: {phase} {millis:.3} ms for {count}\n")
                    }
                }
            };
            let mut stream = stderr.borrow_mut();
            put(*stream, &text);
            drop(stream.flush());
        };
        run(
            Progress::new(&report, self.verbose.then_some(clock)),
            &mut self.sources,
        )
    }

    /// Whether `--verbose` is active on this output sink.
    pub fn is_verbose(&self) -> bool {
        self.verbose
    }

    /// The colours of stderr: on when it is a terminal and colour is wanted.
    pub fn palette(&self) -> Palette {
        Palette::new(self.terminal.stderr && self.terminal.colour)
    }

    /// The colours of stdout: on when it is a terminal and colour is wanted.
    pub fn result_palette(&self) -> Palette {
        Palette::new(self.terminal.stdout && self.terminal.colour)
    }

    /// The texts diagnostics point into. A reader registers each file here.
    pub fn sources(&mut self) -> &mut Sources {
        &mut self.sources
    }

    /// The texts registered so far.
    pub fn registered(&self) -> &Sources {
        &self.sources
    }

    /// Every diagnostic reported so far, in order.
    pub fn reported(&self) -> &[Diagnostic] {
        &self.reported
    }

    /// A result: `text` to stdout as it is.
    pub fn line(&mut self, text: &str) {
        put(self.stdout, text);
    }

    /// What the command itself has to say: `text` to stderr, always.
    pub fn say(&mut self, text: &str) {
        put(self.stderr, text);
    }

    /// Progress: `text` to stderr when it is a terminal or under
    /// `--verbose`, and nowhere under `--json` or on a quiet pipe.
    pub fn progress(&mut self, text: &str) {
        if !self.json && (self.terminal.stderr || self.verbose) {
            put(self.stderr, text);
        }
    }

    /// Reports `diagnostics`: as text on stderr, one after another with an
    /// empty line between two; under `--json` they are kept for `finish`.
    pub fn diagnostics(&mut self, diagnostics: &[Diagnostic]) {
        for diagnostic in diagnostics {
            if !self.json {
                if !self.reported.is_empty() {
                    put(self.stderr, "\n");
                }
                let text = render::text(diagnostic, &self.sources, self.palette());
                put(self.stderr, &text);
            }
            self.reported.push(diagnostic.clone());
        }
    }

    /// The end of the command: under `--json`, the one object with every
    /// diagnostic reported; then both streams are flushed.
    pub fn finish(&mut self) {
        if self.json {
            let object = render::json_with(&self.reported, &self.sources, &self.members);
            put(self.stdout, &object);
            put(self.stdout, "\n");
        }
        drop(self.stdout.flush());
        drop(self.stderr.flush());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gripsack_manifest::diag::Code;

    fn terminal(stderr: bool) -> Terminal {
        Terminal {
            stdout: false,
            stderr,
            colour: false,
        }
    }

    /// What a command that says one thing of each kind leaves on the streams.
    fn written(terminal: Terminal, verbose: bool, json: bool) -> (String, String) {
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let mut out = Output::new(&mut stdout, &mut stderr, terminal);
        out.set_verbose(verbose);
        out.set_json(json);
        out.progress("progress\n");
        out.say("said\n");
        out.line("result\n");
        out.diagnostics(&[Diagnostic::new(Code::NoWorkspace, "one")]);
        out.diagnostics(&[Diagnostic::new(Code::NoWorkspace, "two")]);
        out.finish();
        (
            String::from_utf8(stdout).unwrap(),
            String::from_utf8(stderr).unwrap(),
        )
    }

    #[test]
    fn progress_is_for_a_terminal_or_verbose_and_never_for_a_pipe() {
        let diagnostics = "error[E0404]: one\n\nerror[E0404]: two\n";
        assert_eq!(
            written(terminal(false), false, false),
            ("result\n".into(), format!("said\n{diagnostics}"))
        );
        for (on_terminal, verbose) in [(true, false), (false, true)] {
            assert_eq!(
                written(terminal(on_terminal), verbose, false),
                ("result\n".into(), format!("progress\nsaid\n{diagnostics}"))
            );
        }
    }

    #[test]
    fn json_is_one_object_on_stdout_and_no_text() {
        let (stdout, stderr) = written(terminal(false), false, true);
        assert_eq!(stderr, "said\n");
        let object = stdout.strip_prefix("result\n").unwrap();
        assert!(object.starts_with("{\"diagnostics\":[{\"code\":\"E0404\""));
        assert_eq!(object.matches("\"code\"").count(), 2);
        assert!(object.ends_with("]}\n"));
    }

    #[test]
    fn colour_follows_each_stream() {
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let both = Terminal {
            stdout: false,
            stderr: true,
            colour: true,
        };
        let out = Output::new(&mut stdout, &mut stderr, both);
        assert!(out.palette().enabled);
        assert!(!out.result_palette().enabled);
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let unwanted = Terminal {
            stdout: true,
            stderr: true,
            colour: false,
        };
        let out = Output::new(&mut stdout, &mut stderr, unwanted);
        assert!(!out.palette().enabled);
    }
}
