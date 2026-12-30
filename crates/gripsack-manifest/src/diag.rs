//! Spec: docs/spec/cli.md
//!
//! Diagnostics as data: `Code`, `Span`, `Diagnostic`, `Report`, `Sources`.
//! Nothing here prints. `gripsack-cli` renders a `Report` as text or JSON.

mod code;

pub use code::{
    BugCode, Code, CommandCode, DeclarationCode, DeployCode, FetchCode, FileCode, LockCode,
    StoreCode, WorkspaceCode,
};

/// Which source text a span points into. Handed out by [`Sources::add`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId(pub u32);

/// A byte range of one source text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Span {
    /// The text the range is in.
    pub file: FileId,
    /// The first byte of the range.
    pub start: u32,
    /// The byte after the last one of the range.
    pub end: u32,
}

fn clamp(position: usize) -> u32 {
    u32::try_from(position).unwrap_or(u32::MAX)
}

impl Span {
    /// The span of `range` in `file`. A position past 4 GiB is clamped: no
    /// text that long is ever read.
    pub fn new(file: FileId, range: std::ops::Range<usize>) -> Self {
        Span {
            file,
            start: clamp(range.start),
            end: clamp(range.end),
        }
    }
}

/// A value with the place it was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spanned<T> {
    /// What was written, lowered.
    pub value: T,
    /// Where it was written.
    pub span: Span,
}

impl<T> Spanned<T> {
    /// `value`, written at `span`.
    pub fn new(value: T, span: Span) -> Self {
        Spanned { value, span }
    }
}

/// Whether a diagnostic fails the command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// The command fails: an `E` code.
    Error,
    /// The command goes on: a `W` code.
    Warning,
}

/// Suggest the unique closest candidate to `query` by restricted
/// Damerau-Levenshtein (OSA) edit distance (ASCII case-insensitive, `#488`).
/// Returns `None` when no candidate is close enough or two candidates tie.
pub fn did_you_mean<'a>(
    query: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    let q: Vec<u8> = query.bytes().map(|b| b.to_ascii_lowercase()).collect();
    if q.is_empty() {
        return None;
    }
    let mut best: Option<(&'a str, usize)> = None;
    let mut tied = false;
    for candidate in candidates {
        let c: Vec<u8> = candidate.bytes().map(|b| b.to_ascii_lowercase()).collect();
        if c.is_empty() || c == q {
            continue;
        }
        let max_len = q.len().max(c.len());
        let limit = if max_len <= 2 {
            0
        } else if max_len <= 5 {
            1
        } else {
            2
        };
        if limit == 0 || q.len().abs_diff(c.len()) > limit {
            continue;
        }
        let dist = osa_distance(&q, &c);
        if dist > limit {
            continue;
        }
        match best {
            None => {
                best = Some((candidate, dist));
                tied = false;
            }
            Some((_, best_dist)) if dist < best_dist => {
                best = Some((candidate, dist));
                tied = false;
            }
            Some((prev, best_dist)) if dist == best_dist && prev != candidate => {
                tied = true;
            }
            Some(_) => {}
        }
    }
    if tied { None } else { best.map(|(c, _)| c) }
}

/// Optimal String Alignment (restricted Damerau-Levenshtein) edit distance
/// without indexing.
fn osa_distance(a: &[u8], b: &[u8]) -> usize {
    let m = a.len();
    let n = b.len();
    let width = n.saturating_add(1);
    let mut dp = vec![0usize; m.saturating_add(1).saturating_mul(width)];
    let idx = |i: usize, j: usize| i.saturating_mul(width).saturating_add(j);
    let get = |dp: &[usize], i: usize, j: usize| dp.get(idx(i, j)).copied().unwrap_or(usize::MAX);
    let set = |dp: &mut [usize], i: usize, j: usize, v: usize| {
        if let Some(slot) = dp.get_mut(idx(i, j)) {
            *slot = v;
        }
    };
    for i in 0..=m {
        set(&mut dp, i, 0, i);
    }
    for j in 0..=n {
        set(&mut dp, 0, j, j);
    }
    for (i0, &ai) in a.iter().enumerate() {
        let i = i0.saturating_add(1);
        for (j0, &bj) in b.iter().enumerate() {
            let j = j0.saturating_add(1);
            let cost = usize::from(ai != bj);
            let del = get(&dp, i0, j).saturating_add(1);
            let ins = get(&dp, i, j0).saturating_add(1);
            let sub = get(&dp, i0, j0).saturating_add(cost);
            let mut val = del.min(ins).min(sub);
            if i0 > 0
                && j0 > 0
                && a.get(i0.saturating_sub(1)).copied() == Some(bj)
                && b.get(j0.saturating_sub(1)).copied() == Some(ai)
            {
                let trans = get(&dp, i0.saturating_sub(1), j0.saturating_sub(1)).saturating_add(1);
                val = val.min(trans);
            }
            set(&mut dp, i, j, val);
        }
    }
    get(&dp, m, n)
}

/// One finding: what is wrong, where, and what to write instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// Which failure it is.
    pub code: Code,
    /// What is wrong, in terms of the user's file.
    pub message: String,
    /// The text that is wrong, when a file holds it.
    pub primary: Option<Span>,
    /// Other places that explain it, each with what to say there.
    pub labels: Vec<(Span, String)>,
    /// Facts that explain it, one line each.
    pub notes: Vec<String>,
    /// What to write or run instead.
    pub help: Option<String>,
}

impl Diagnostic {
    /// A diagnostic with a code and a message, and nothing else yet.
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Diagnostic {
            code,
            message: message.into(),
            primary: None,
            labels: Vec::new(),
            notes: Vec::new(),
            help: None,
        }
    }

    /// The same, pointing at `span`.
    pub fn at(mut self, span: Span) -> Self {
        self.primary = Some(span);
        self
    }

    /// The same, with `text` said at a second place.
    pub fn label(mut self, span: Span, text: impl Into<String>) -> Self {
        self.labels.push((span, text.into()));
        self
    }

    /// The same, with one more note.
    pub fn note(mut self, text: impl Into<String>) -> Self {
        self.notes.push(text.into());
        self
    }

    /// The same, with `text` as its help line.
    pub fn help(mut self, text: impl Into<String>) -> Self {
        self.help = Some(text.into());
        self
    }

    /// Whether it is an error or a warning: its code's.
    pub fn severity(&self) -> Severity {
        self.code.severity()
    }
}

/// One or more diagnostics in the order they are shown. Never empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report(Vec<Diagnostic>);

impl Report {
    /// The report of `diagnostics`, sorted by position, or `None` when there
    /// is nothing to report.
    pub fn new(mut diagnostics: Vec<Diagnostic>) -> Option<Self> {
        if diagnostics.is_empty() {
            return None;
        }
        diagnostics.sort_by_key(|diagnostic| (diagnostic.primary, diagnostic.code));
        Some(Report(diagnostics))
    }

    /// The report of `diagnostics` as they are listed: those of one file
    /// sorted already, a file's before its lock's, or `None` when there is
    /// nothing to report.
    pub fn in_order(diagnostics: Vec<Diagnostic>) -> Option<Self> {
        if diagnostics.is_empty() {
            return None;
        }
        Some(Report(diagnostics))
    }

    /// The report of one diagnostic.
    pub fn one(diagnostic: Diagnostic) -> Self {
        Report(vec![diagnostic])
    }

    /// What the report holds, in order.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.0
    }
}

/// A line and a column, both from 1. The column counts characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// The line, from 1.
    pub line: u32,
    /// The character in the line, from 1.
    pub column: u32,
}

/// The texts spans point into, each with the name shown for it.
#[derive(Debug, Clone, Default)]
pub struct Sources {
    files: Vec<(String, String)>,
}

impl Sources {
    /// No text yet.
    pub fn new() -> Self {
        Sources::default()
    }

    /// Registers `text` under the name shown for it, and returns the id its
    /// spans carry.
    pub fn add(&mut self, name: impl Into<String>, text: impl Into<String>) -> FileId {
        let id = FileId(clamp(self.files.len()));
        self.files.push((name.into(), text.into()));
        id
    }

    fn file(&self, id: FileId) -> Option<&(String, String)> {
        self.files.get(usize::try_from(id.0).ok()?)
    }

    /// The name shown for `id`.
    pub fn name(&self, id: FileId) -> Option<&str> {
        self.file(id).map(|(name, _)| name.as_str())
    }

    /// The whole text of `id`.
    pub fn text(&self, id: FileId) -> Option<&str> {
        self.file(id).map(|(_, text)| text.as_str())
    }

    /// The text of `file` before byte `offset`. An offset inside a character
    /// or past the end is moved back to the nearest boundary.
    fn before(&self, file: FileId, offset: u32) -> Option<&str> {
        let text = self.text(file)?;
        let mut offset = usize::try_from(offset).ok()?.min(text.len());
        while !text.is_char_boundary(offset) {
            offset = offset.saturating_sub(1);
        }
        text.get(..offset)
    }

    /// The bytes `span` covers in its text, with each end moved back to a
    /// character boundary inside the text, so that the range can always be
    /// sliced. `None` when the text is not registered.
    pub fn range(&self, span: Span) -> Option<std::ops::Range<usize>> {
        let start = self.before(span.file, span.start)?.len();
        let end = self.before(span.file, span.end)?.len();
        Some(start..end.max(start))
    }

    /// Where byte `offset` of `file` is.
    pub fn position(&self, file: FileId, offset: u32) -> Option<Position> {
        let before = self.before(file, offset)?;
        let line = before.matches('\n').count().saturating_add(1);
        let column = before
            .rsplit('\n')
            .next()
            .map_or(0, |tail| tail.chars().count())
            .saturating_add(1);
        Some(Position {
            line: clamp(line),
            column: clamp(column),
        })
    }

    /// The line that holds byte `offset`, without its line ending.
    pub fn line(&self, file: FileId, offset: u32) -> Option<&str> {
        let before = self.before(file, offset)?;
        let start = before
            .rfind('\n')
            .map_or(0, |newline| newline.saturating_add(1));
        let line = self.text(file)?.get(start..)?.split('\n').next()?;
        Some(line.strip_suffix('\r').unwrap_or(line))
    }
}
