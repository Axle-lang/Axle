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

use serde::Serialize;
use serde_json::Value;

use axle_diagnostics::Span;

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

#[cfg(test)]
mod tests {
    use axle_codegen::CodegenError;
    use axle_lexer::LexError;
    use axle_parser::ParseError;
    use axle_sema::ErrorCode;
    use axle_sema::SemanticError;

    use super::*;
    use serde_json::json;

    // ── line_col ─────────────────────────────────────────────────────
    //
    // Every diagnostic's (line, col) traces back to this function. A
    // regression here silently mis-points every rendered diagnostic at
    // the wrong source location.

    #[test]
    fn test_line_col_start_of_source_is_line_one_col_one() {
        assert_eq!(line_col("hello", 0), (1, 1));
    }

    #[test]
    fn test_line_col_mid_first_line_counts_bytes_plus_one() {
        assert_eq!(line_col("hello", 3), (1, 4));
    }

    #[test]
    fn test_line_col_after_newline_resets_column_to_one() {
        let src = "abc\ndef";
        assert_eq!(line_col(src, 4), (2, 1));
        assert_eq!(line_col(src, 6), (2, 3));
    }

    /// Anti-regression: the column counts **characters**, not bytes — a
    /// multi-byte UTF-8 prefix (`é` = 2 bytes) must not push a later
    /// column past its true on-screen position.
    #[test]
    fn test_line_col_counts_characters_not_bytes_across_multibyte_prefix() {
        let src = "héllo";
        let byte_of_second_l = src.char_indices().nth(2).unwrap().0;
        assert_eq!(line_col(src, byte_of_second_l), (1, 3));
    }

    // ── cap ──────────────────────────────────────────────────────────

    #[test]
    fn test_cap_under_limit_returns_all_untruncated() {
        let items = vec![json!(1), json!(2)];
        let (out, total) = cap(items.clone(), 5);
        assert_eq!(out, items);
        assert_eq!(total, 2);
    }

    #[test]
    fn test_cap_over_limit_truncates_to_max_and_reports_original_total() {
        let items: Vec<Value> = (0..10).map(|i| json!(i)).collect();
        let (out, total) = cap(items, 3);
        assert_eq!(out, vec![json!(0), json!(1), json!(2)]);
        assert_eq!(total, 10, "the ORIGINAL count must survive truncation");
    }

    // ── from_lex / from_parse / from_sema / from_codegen ────────────────
    //
    // Each maps a phase-specific error type into the stable MCP JSON
    // shape. Asserting the exact `Value` (not "is non-empty") is what
    // catches a swapped field or a wrong literal code/severity.

    #[test]
    fn test_from_lex_renders_exact_mcp_shape() {
        let err = LexError::new("unterminated string".to_string(), Span::new(2, 5));
        let out = from_lex(&[err], "ab\"cd");
        assert_eq!(
            out,
            vec![json!({
                "code": "LEX",
                "severity": "error",
                "message": "unterminated string",
                "span": {"start": 2, "end": 5, "line": 1, "col": 3},
            })]
        );
    }

    #[test]
    fn test_from_parse_with_hint_includes_hint_field() {
        let err = ParseError::with_hint("expected `)`", Span::new(1, 2), "insert `)` here");
        let out = from_parse(&[err], "(a");
        assert_eq!(
            out,
            vec![json!({
                "code": "PARSE",
                "severity": "error",
                "message": "expected `)`",
                "span": {"start": 1, "end": 2, "line": 1, "col": 2},
                "hint": "insert `)` here",
            })]
        );
    }

    /// Anti-regression for `#[serde(skip_serializing_if = "Option::is_none")]`
    /// on `hint`: a `None` hint must OMIT the key entirely, never
    /// serialize `"hint": null` (a consumer checking `.get("hint")` would
    /// otherwise see a spurious `Some(Null)`).
    #[test]
    fn test_from_parse_without_hint_omits_hint_key() {
        let err = ParseError::new("stray token", Span::new(0, 1));
        let out = from_parse(&[err], "@");
        let obj = out[0].as_object().expect("from_parse emits a JSON object");
        assert!(
            !obj.contains_key("hint"),
            "a None hint must omit the key, got {out:?}"
        );
    }

    #[test]
    fn test_from_sema_renders_stable_error_code() {
        let err = SemanticError::new(ErrorCode::E0002, "undefined variable `x`", Span::new(0, 1));
        let out = from_sema(&[err], "x");
        assert_eq!(
            out,
            vec![json!({
                "code": "E0002",
                "severity": "error",
                "message": "undefined variable `x`",
                "span": {"start": 0, "end": 1, "line": 1, "col": 1},
            })]
        );
    }

    #[test]
    fn test_from_codegen_uses_display_message_fixed_code_and_zero_span() {
        // `CodegenError::span()` / `.hint()` always return `None` today —
        // every surviving variant is module-wide or shape-only (see
        // `axle_codegen::error::CodegenError::span`'s doc comment) — so
        // the zero-span fallback is the only shape `from_codegen` ever
        // actually renders in production.
        let err = CodegenError::LlvmError {
            message: "bad module".to_string(),
        };
        let out = from_codegen(&[err], "whatever");
        assert_eq!(
            out,
            vec![json!({
                "code": "CODEGEN",
                "severity": "error",
                "message": "LLVM error: bad module",
                "span": {"start": 0, "end": 0, "line": 1, "col": 1},
            })]
        );
    }
}
