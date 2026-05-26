//! `textDocument/semanticTokens/full` handler.
//!
//! Walks the HIR producing one token per expression whose span we
//! can classify. Tokens are emitted in document order (SpanIndex
//! already sorts them by start offset — we rebuild that order
//! explicitly here to stay independent of index construction).
//!
//! The wire format is a flat `Vec<u32>` of 5-tuples
//! `(deltaLine, deltaChar, length, tokenType, tokenModifiers)`
//! where the first tuple is absolute and subsequent ones are
//! deltas from the previous token — handled by [`encode_tokens`].

use crate::document::Document;
use axle_diagnostics::{SourceId, Span};
use axle_hir::{walk_hir_expr, walk_hir_program, HirCallTarget, HirExpr, HirExprKind, HirVisit};
use tower_lsp::lsp_types::{
    SemanticToken, SemanticTokenType, SemanticTokens, SemanticTokensLegend,
};

/// Legend advertised in `initialize`'s capabilities. Indices below
/// reference this array — keep them in lock-step with `TOKEN_TYPES`
/// constants.
pub fn legend() -> SemanticTokensLegend {
    SemanticTokensLegend {
        token_types: token_types(),
        token_modifiers: Vec::new(),
    }
}

pub fn token_types() -> Vec<SemanticTokenType> {
    vec![
        SemanticTokenType::VARIABLE,  // 0
        SemanticTokenType::PARAMETER, // 1
        SemanticTokenType::FUNCTION,  // 2
        SemanticTokenType::METHOD,    // 3
        SemanticTokenType::PROPERTY,  // 4
        SemanticTokenType::TYPE,      // 5
        SemanticTokenType::STRING,    // 6
        SemanticTokenType::NUMBER,    // 7
    ]
}

const T_VARIABLE: u32 = 0;
const T_PARAMETER: u32 = 1;
const T_FUNCTION: u32 = 2;
const T_METHOD: u32 = 3;
const T_PROPERTY: u32 = 4;
const T_TYPE: u32 = 5;
const T_STRING: u32 = 6;
const T_NUMBER: u32 = 7;

pub fn tokens(doc: &Document) -> SemanticTokens {
    let Some(report) = &doc.report else {
        return SemanticTokens::default();
    };
    let Some(analysis) = &report.analysis else {
        return SemanticTokens::default();
    };
    let mut collector = TokenCollector {
        raw: Vec::new(),
        source: report.source_id,
    };
    walk_hir_program(&mut collector, &analysis.hir);
    SemanticTokens {
        result_id: None,
        data: encode_tokens(&collector.raw, &report.source_map, report.source_id),
    }
}

/// Raw, pre-encoding token: byte span + token type. Converted to
/// delta-compressed LSP form by [`encode_tokens`].
struct RawToken {
    span: Span,
    ty: u32,
}

struct TokenCollector {
    raw: Vec<RawToken>,
    source: SourceId,
}

impl TokenCollector {
    fn push(&mut self, span: Span, ty: u32) {
        self.raw.push(RawToken { span, ty });
    }
}

impl HirVisit for TokenCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if expr.span.source() == self.source && !expr.span.source().is_anonymous() {
            match &expr.kind {
                HirExprKind::Local(_) => self.push(expr.span, T_VARIABLE),
                HirExprKind::Param(_) => self.push(expr.span, T_PARAMETER),
                HirExprKind::Field(_) => self.push(expr.span, T_PROPERTY),
                HirExprKind::Call(call) => match call.target {
                    HirCallTarget::Function(_) | HirCallTarget::Builtin(_) => {
                        self.push(expr.span, T_FUNCTION)
                    }
                    HirCallTarget::Method { .. } => self.push(expr.span, T_METHOD),
                    HirCallTarget::Constructor(_) => self.push(expr.span, T_TYPE),
                    HirCallTarget::VectorBuiltin { .. } => self.push(expr.span, T_FUNCTION),
                    HirCallTarget::Lambda(_) | HirCallTarget::Import(_) => {}
                },
                HirExprKind::StringLiteral(_) => self.push(expr.span, T_STRING),
                HirExprKind::IntLiteral(_) | HirExprKind::FloatLiteral(_) => {
                    self.push(expr.span, T_NUMBER)
                }
                HirExprKind::StructInit(_) => self.push(expr.span, T_TYPE),
                _ => {}
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// Resolve each `RawToken` into `(line, character, length, type)`
/// via the SourceMap, then encode as delta-compressed LSP tokens.
fn encode_tokens(
    raw: &[RawToken],
    source_map: &axle_diagnostics::SourceMap,
    source: SourceId,
) -> Vec<SemanticToken> {
    let mut resolved: Vec<(u32, u32, u32, u32)> = Vec::with_capacity(raw.len());
    for t in raw {
        let start = match source_map.locate(source, t.span.start()) {
            Some(l) => l,
            None => continue,
        };
        let end = match source_map.locate(source, t.span.end()) {
            Some(l) => l,
            None => continue,
        };
        // Require single-line tokens — LSP's delta format can't
        // encode multi-line tokens directly.
        if start.line != end.line {
            continue;
        }
        let line = start.line.saturating_sub(1);
        let character = start.column.saturating_sub(1);
        let length = end.column.saturating_sub(start.column);
        resolved.push((line, character, length, t.ty));
    }
    resolved.sort_by_key(|r| (r.0, r.1));

    let mut out = Vec::with_capacity(resolved.len());
    let mut prev_line = 0u32;
    let mut prev_char = 0u32;
    for (line, character, length, ty) in resolved {
        let delta_line = line - prev_line;
        let delta_start = if delta_line == 0 {
            character - prev_char
        } else {
            character
        };
        out.push(SemanticToken {
            delta_line,
            delta_start,
            length,
            token_type: ty,
            token_modifiers_bitset: 0,
        });
        prev_line = line;
        prev_char = character;
    }
    out
}
