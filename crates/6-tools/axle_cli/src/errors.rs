//! Unified error rendering across all compilation passes.
//!
//! Every diagnostic is funneled through [`ariadne`] for a consistent
//! frame / source-snippet / label layout:
//!
//! ```text
//! [E0501] Error: Use of `buf` after it was consumed by an `own` argument
//!    ╭─[ prog.axle:7:12 ]
//!    │
//!  7 │     return buf[0] as i32;
//!    │            ─┬─
//!    │             ╰─── used here
//!    │
//!    │ Help: Move the read above the consuming call, or clone the value.
//! ───╯
//! ```
//!
//! The header carries the message once. The note under the primary span says
//! what that source is (`used here`), from the error's own `primary_label`;
//! an error that names none gets a bare `here`, never the message again.
//!
//! Errors that carry secondary [`labels`] render every entry as an
//! additional note pointing at the related span. Errors with only the
//! primary span still render the frame + snippet — just without the
//! extra annotations.
//!
//! [`labels`]: axle_sema::SemanticError::labels

use std::ops::Range;
use std::path::Path;

use ariadne::{Color, Label, Report, ReportKind, Source};

use axle_diagnostics::{SourceId, Span};
use axle_sema::DEFAULT_PRIMARY_LABEL;

/// The source texts a diagnostic may point into, keyed by the
/// [`SourceId`] its span carries.
///
/// A `Span` is a byte offset *within one file*. Rendering it against a
/// different file lands somewhere arbitrary — the report shows a real
/// line of a real file, just not the one the error is about.
///
/// There is one entry per **file** (`axle_project::unit::unit`), across every
/// crate of a workspace, so an error raised in a dependency's third
/// module is framed by that module and its line number counts from it.
///
/// Spans that carry no file — `SourceId::ANONYMOUS`, stamped on the nodes
/// sema synthesises — resolve to the fallback, which is the root crate's
/// entry.
pub struct SourceIndex<'a> {
    files: Vec<(SourceId, &'a str, &'a str)>,
    fallback: (&'a str, &'a str),
}

impl<'a> SourceIndex<'a> {
    /// A single-file compilation: every span belongs to `path`.
    pub fn single(path: &'a str, source: &'a str) -> Self {
        Self {
            files: Vec::new(),
            fallback: (path, source),
        }
    }

    /// A multi-file compilation whose unmapped spans frame against
    /// `(path, source)`. Register each file with [`Self::push`].
    pub fn with_fallback(path: &'a str, source: &'a str) -> Self {
        Self::single(path, source)
    }

    pub fn push(&mut self, id: SourceId, path: &'a str, source: &'a str) {
        self.files.push((id, path, source));
    }

    /// The file `span` belongs to and the 1-based line its start sits on.
    ///
    /// The line is counted here rather than taken from a table, because the
    /// only consumer is the profile map — written once per build, over a few
    /// hundred functions — and a line index kept for it would be a structure
    /// to maintain for one reader.
    pub fn locate(&self, span: Span) -> (&'a str, Option<u32>) {
        let (path, text) = self.resolve(span);
        let start = span.start() as usize;
        if start > text.len() {
            return (path, None);
        }
        let line = text
            .get(..start)
            .map(|before| before.bytes().filter(|b| *b == b'\n').count() as u32 + 1);
        (path, line)
    }

    /// The source text `span` covers, or `None` when its offsets fall outside
    /// the file it names (a synthesised node framed against the fallback).
    fn excerpt(&self, span: Span) -> Option<&'a str> {
        let (_, text) = self.resolve(span);
        text.get(span.start() as usize..span.end() as usize)
    }

    /// Whether `span` points into a file the compilation read, rather than at
    /// a node sema synthesised.
    pub fn has_text_for(&self, span: Span) -> bool {
        span.is_source() && !span.source().is_anonymous()
    }

    /// `file:line` of `span`, the file named without its directories; `None`
    /// for a span that points into no file.
    pub fn place_of(&self, span: Span) -> Option<String> {
        if !self.has_text_for(span) {
            return None;
        }
        let (path, line) = self.locate(span);
        let file = Path::new(path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(path);
        Some(match line {
            Some(line) => format!("{file}:{line}"),
            None => file.to_string(),
        })
    }

    /// The source `span` covers, its whitespace collapsed to single spaces;
    /// `None` for a span that points into no file or covers no text.
    pub fn written_at(&self, span: Span) -> Option<String> {
        if !self.has_text_for(span) {
            return None;
        }
        let words: Vec<&str> = self.excerpt(span)?.split_whitespace().collect();
        match words.is_empty() {
            true => None,
            false => Some(words.join(" ")),
        }
    }

    /// The text `span`'s offsets index into, and the path to name it by.
    fn resolve(&self, span: Span) -> (&'a str, &'a str) {
        let id = span.source();
        self.files
            .iter()
            .find(|(fid, _, _)| *fid == id)
            .map_or(self.fallback, |(_, path, text)| (*path, *text))
    }
}

/// Convert an Axle [`Span`] (byte offsets, as produced by the lexer)
/// into the **char**-offset range ariadne's `Source::from(&str)`
/// expects. Mixing the two silently mislocates every diagnostic after
/// the first multi-byte UTF-8 character in the file (e.g. box-drawing
/// `─` in a comment shifts every later span forward by 2 positions).
fn span_range(source: &str, span: Span) -> Range<usize> {
    let start = byte_to_char(source, span.start() as usize);
    let end = byte_to_char(source, span.end() as usize);
    // ariadne degrades zero-length spans to no underline — widen to
    // 1 char so the user always sees something at the reported position.
    if end > start {
        start..end
    } else {
        start..start.saturating_add(1)
    }
}

/// Convert a byte offset into a char offset in `source`. Offsets past
/// the end clamp to the total char count; offsets that land inside a
/// multi-byte sequence round down to the start of that char.
fn byte_to_char(source: &str, byte_offset: usize) -> usize {
    if byte_offset == 0 {
        return 0;
    }
    let mut count = 0usize;
    for (i, _) in source.char_indices() {
        if i >= byte_offset {
            return count;
        }
        count += 1;
    }
    count
}

/// The primary span of a diagnostic and the short note written under it.
#[derive(Clone, Copy)]
struct Primary<'a> {
    span: Span,
    label: &'a str,
}

impl<'a> Primary<'a> {
    fn at(span: Span, label: Option<&'a str>) -> Self {
        Self {
            span,
            label: label.unwrap_or(DEFAULT_PRIMARY_LABEL),
        }
    }
}

/// Render a single diagnostic via ariadne. The primary span carries
/// the bright color; secondary labels render with a muted color so the
/// eye lands on the offending expression first.
fn render(
    path: &str,
    source: &str,
    code: &str,
    message: &str,
    primary: Primary<'_>,
    labels: &[(Span, String)],
    hint: Option<&str>,
) {
    let path_owned = path.to_string();
    let primary_range = span_range(source, primary.span);
    let anchor = primary_range.start;
    let mut report = Report::build(ReportKind::Error, (path_owned.as_str(), anchor..anchor))
        .with_code(code)
        .with_message(message)
        .with_label(
            Label::new((path_owned.as_str(), primary_range))
                .with_color(Color::Red)
                .with_message(primary.label),
        );
    for (lspan, ltext) in labels {
        report = report.with_label(
            Label::new((path_owned.as_str(), span_range(source, *lspan)))
                .with_color(Color::Cyan)
                .with_message(ltext),
        );
    }
    if let Some(h) = hint {
        report = report.with_help(h);
    }
    let _ = report
        .finish()
        .eprint((path_owned.as_str(), Source::from(source)));
}

pub fn print_lex_errors(path: &str, source: &str, errors: &[axle_lexer::LexError]) {
    for error in errors {
        render(
            path,
            source,
            "LEX",
            &error.message,
            Primary::at(error.span, None),
            &error.labels,
            None,
        );
    }
}

pub fn print_parse_errors(path: &str, source: &str, errors: &[axle_parser::ParseError]) {
    for error in errors {
        render(
            path,
            source,
            "PARSE",
            &error.message,
            Primary::at(error.span, None),
            &error.labels,
            error.hint.as_deref(),
        );
    }
}

pub fn print_semantic_errors(sources: &SourceIndex, errors: &[axle_sema::SemanticError]) {
    for error in errors {
        let code = format!("{}", error.code);
        // Each error frames against the file its own span indexes into —
        // a workspace error raised in a dependency shows the dependency.
        let (path, source) = sources.resolve(error.span);
        render(
            path,
            source,
            &code,
            &error.message,
            Primary::at(error.span, error.primary_label.as_deref()),
            &error.labels,
            error.hint.as_deref(),
        );
    }
}

pub fn print_codegen_errors(sources: &SourceIndex, errors: &[axle_codegen::CodegenError]) {
    for error in errors {
        let message = error.to_string();
        match error.span() {
            Some(span) => {
                let (path, source) = sources.resolve(span);
                render(
                    path,
                    source,
                    "CODEGEN",
                    &message,
                    Primary::at(span, None),
                    &[],
                    error.hint().as_deref(),
                );
            }
            None => {
                // No span — fall back to a header-only report so the
                // user still sees the error code prefix.
                eprintln!("error[CODEGEN]: {}", message);
                if let Some(h) = error.hint() {
                    eprintln!("  help: {}", h);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span_in(id: u32) -> Span {
        Span::with_source(SourceId::new(id), 0, 1)
    }

    #[test]
    fn test_source_index_single_resolves_every_span_to_the_one_file() {
        let idx = SourceIndex::single("main.axle", "let x = 1;");
        assert_eq!(idx.resolve(span_in(0)).0, "main.axle");
        assert_eq!(idx.resolve(span_in(7)).0, "main.axle");
    }

    /// The bug this exists to prevent: a byte offset from one crate
    /// framed against another crate's text lands on an unrelated line.
    #[test]
    fn test_source_index_frames_each_span_against_its_own_crate() {
        let mut idx = SourceIndex::with_fallback("app/src", "root text");
        idx.push(SourceId::new(0), "app/src", "root text");
        idx.push(SourceId::new(1), "dep/src", "dep text");
        assert_eq!(idx.resolve(span_in(0)), ("app/src", "root text"));
        assert_eq!(idx.resolve(span_in(1)), ("dep/src", "dep text"));
    }

    /// A synthesised node carries no file; it frames against the root
    /// rather than dropping the report.
    #[test]
    fn test_source_index_anonymous_span_falls_back_to_the_root() {
        let mut idx = SourceIndex::with_fallback("app/src", "root text");
        idx.push(SourceId::new(1), "dep/src", "dep text");
        let anon = Span::with_source(SourceId::ANONYMOUS, 0, 1);
        assert_eq!(idx.resolve(anon), ("app/src", "root text"));
    }
}
