//! Layer: L4 — Handlers.
//!
//! Typed compiler diagnostics → a stable JSON shape. The compiler hands
//! every phase its errors as data (`Vec<SemanticError>`, …) with public
//! fields; this module reads those fields and renders `{ code, severity,
//! message, span:{start,end,line,col}, hint, labels }` — so the agent
//! never scrapes the ariadne stderr frame.
//!
//! Entry: `from_{lex,parse,sema,codegen}` take the phase's error slice
//! plus the source string (for byte→line/col) and return `Vec<Value>`
//! ready to drop into an [`crate::envelope::Envelope`].

use axle_diagnostics::Span;
use serde::Serialize;
use serde_json::Value;

/// Default cap on diagnostics returned in one envelope. A program with
/// hundreds of errors would otherwise flood the response; the reader gets
/// the first `MAX_DIAGNOSTICS` plus a `truncated` flag and the total.
pub const MAX_DIAGNOSTICS: usize = 25;

/// Truncate a diagnostics list to `max`, returning the (possibly shorter)
/// list and the original total so the caller can flag truncation.
pub fn cap(mut diagnostics: Vec<Value>, max: usize) -> (Vec<Value>, usize) {
    let total = diagnostics.len();
    if total > max {
        diagnostics.truncate(max);
    }
    (diagnostics, total)
}

#[derive(Serialize)]
struct SpanJson {
    start: usize,
    end: usize,
    line: usize,
    col: usize,
}

#[derive(Serialize)]
struct LabelJson {
    message: String,
    span: SpanJson,
}

/// One diagnostic in the stable MCP shape.
#[derive(Serialize)]
struct DiagnosticJson {
    code: String,
    severity: &'static str,
    message: String,
    span: SpanJson,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    labels: Vec<LabelJson>,
}

/// Resolve a byte offset into a 1-based (line, column) pair, counting
/// columns in characters so a multi-byte prefix doesn't skew the report.
/// Shared with the introspection views (e.g. the spy access sites).
pub(crate) fn line_col(source: &str, byte: usize) -> (usize, usize) {
    let mut line = 1usize;
    let mut col = 1usize;
    for (i, ch) in source.char_indices() {
        if i >= byte {
            break;
        }
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

fn span_json(source: &str, span: Span) -> SpanJson {
    let start = span.start() as usize;
    let end = span.end() as usize;
    let (line, col) = line_col(source, start);
    SpanJson {
        start,
        end,
        line,
        col,
    }
}

fn labels_json(source: &str, labels: &[(Span, String)]) -> Vec<LabelJson> {
    labels
        .iter()
        .map(|(span, message)| LabelJson {
            message: message.clone(),
            span: span_json(source, *span),
        })
        .collect()
}

fn to_value(diag: DiagnosticJson) -> Value {
    // Serialising a fixed struct into a `Value` cannot fail; fall back to
    // Null rather than panic so a rendering edge never crashes the server.
    serde_json::to_value(diag).unwrap_or(Value::Null)
}

/// Lexer errors — no code, no hint (the lexer carries neither).
pub fn from_lex(errors: &[axle_lexer::LexError], source: &str) -> Vec<Value> {
    errors
        .iter()
        .map(|e| {
            to_value(DiagnosticJson {
                code: "LEX".to_string(),
                severity: "error",
                message: e.message.clone(),
                span: span_json(source, e.span),
                hint: None,
                labels: labels_json(source, &e.labels),
            })
        })
        .collect()
}

/// Parser errors — carry a hint but no numeric code.
pub fn from_parse(errors: &[axle_parser::ParseError], source: &str) -> Vec<Value> {
    errors
        .iter()
        .map(|e| {
            to_value(DiagnosticJson {
                code: "PARSE".to_string(),
                severity: "error",
                message: e.message.clone(),
                span: span_json(source, e.span),
                hint: e.hint.clone(),
                labels: labels_json(source, &e.labels),
            })
        })
        .collect()
}

/// Semantic errors — the `Exxxx` code renders through `ErrorCode`'s
/// `Display` (its `stable_id`), the same string the ariadne frame shows.
pub fn from_sema(errors: &[axle_sema::SemanticError], source: &str) -> Vec<Value> {
    errors
        .iter()
        .map(|e| {
            to_value(DiagnosticJson {
                code: e.code.to_string(),
                severity: "error",
                message: e.message.clone(),
                span: span_json(source, e.span),
                hint: e.hint.clone(),
                labels: labels_json(source, &e.labels),
            })
        })
        .collect()
}

/// Codegen errors — a span-less internal error renders with a zero span
/// so the shape stays uniform; the message carries the detail.
pub fn from_codegen(errors: &[axle_codegen::CodegenError], source: &str) -> Vec<Value> {
    errors
        .iter()
        .map(|e| {
            let span = e.span().map(|s| span_json(source, s)).unwrap_or(SpanJson {
                start: 0,
                end: 0,
                line: 1,
                col: 1,
            });
            to_value(DiagnosticJson {
                code: "CODEGEN".to_string(),
                severity: "error",
                message: e.to_string(),
                span,
                hint: e.hint(),
                labels: Vec::new(),
            })
        })
        .collect()
}
