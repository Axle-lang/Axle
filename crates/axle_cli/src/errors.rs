//! Unified error rendering across all compilation passes.
//!
//! Every diagnostic is funneled through [`ariadne`] for a consistent
//! frame / source-snippet / label layout:
//!
//! ```text
//! error[E0001]: Type mismatch: declared i32, initializer is string
//!   ┌─ hello.axle:3:9
//!   │
//! 3 │ let x : i32 = "ten";
//!   │     ──        ^^^^^ this is a string literal
//!   │     │
//!   │     declared as i32 here
//!   │
//! help: convert the literal with `Integer.parse("ten")?` or
//!       change the declared type to `string`.
//! ```
//!
//! Errors that carry secondary [`labels`] render every entry as an
//! additional note pointing at the related span. Errors with only the
//! primary span still render the frame + snippet — just without the
//! extra annotations.
//!
//! [`labels`]: axle_sema::SemanticError::labels

use ariadne::{Color, Label, Report, ReportKind, Source};
use axle_diagnostics::Span;

/// Convert an Axle [`Span`] (byte offsets, as produced by the lexer)
/// into the **char**-offset range ariadne's `Source::from(&str)`
/// expects. Mixing the two silently mislocates every diagnostic after
/// the first multi-byte UTF-8 character in the file (e.g. box-drawing
/// `─` in a comment shifts every later span forward by 2 positions).
fn span_range(source: &str, span: Span) -> std::ops::Range<usize> {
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

/// Render a single diagnostic via ariadne. The primary span carries
/// the bright color; secondary labels render with a muted color so the
/// eye lands on the offending expression first.
fn render(
    path: &str,
    source: &str,
    code: &str,
    message: &str,
    primary: Span,
    labels: &[(Span, String)],
    hint: Option<&str>,
) {
    let path_owned = path.to_string();
    let primary_range = span_range(source, primary);
    let anchor = primary_range.start;
    let mut report = Report::build(ReportKind::Error, (path_owned.as_str(), anchor..anchor))
        .with_code(code)
        .with_message(message)
        .with_label(
            Label::new((path_owned.as_str(), primary_range))
                .with_color(Color::Red)
                .with_message(message),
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
            error.span,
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
            error.span,
            &error.labels,
            error.hint.as_deref(),
        );
    }
}

pub fn print_semantic_errors(path: &str, source: &str, errors: &[axle_sema::SemanticError]) {
    for error in errors {
        let code = format!("{}", error.code);
        render(
            path,
            source,
            &code,
            &error.message,
            error.span,
            &error.labels,
            error.hint.as_deref(),
        );
    }
}

pub fn print_codegen_errors(path: &str, source: &str, errors: &[axle_codegen::CodegenError]) {
    for error in errors {
        let message = error.to_string();
        match error.span() {
            Some(span) => render(
                path,
                source,
                "CODEGEN",
                &message,
                span,
                &[],
                error.hint().as_deref(),
            ),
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
