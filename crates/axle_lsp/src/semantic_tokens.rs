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
//!
//! **Scope discipline.** `Call`/`StructInit`/`ScopedPath` HIR
//! nodes carry a span that covers the *whole expression* (parens +
//! args + receiver). Colouring those spans naively paints the
//! arguments in function-blue and field initialisers in type-color
//! — exactly the "args coloriés" complaint. Sema now exposes
//! `HirCallExpr.callee_span` and `HirStructInit.name_span` so we
//! emit a token strictly on the identifier; the recursive walker
//! handles each argument / field separately according to its own
//! `HirExprKind`.

use crate::document::Document;
use axle_diagnostics::{SourceId, Span};
use axle_hir::{
    walk_hir_expr, walk_hir_program, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirTypeDef,
    HirVisit, TypeId,
};
use ropey::Rope;
use tower_lsp::lsp_types::{
    Range, SemanticToken, SemanticTokenType, SemanticTokens, SemanticTokensLegend,
};

/// Legend advertised in `initialize`'s capabilities. Indices below
/// reference this array — keep them in lock-step with the `T_*`
/// constants.
pub fn legend() -> SemanticTokensLegend {
    SemanticTokensLegend {
        token_types: token_types(),
        token_modifiers: Vec::new(),
    }
}

pub fn token_types() -> Vec<SemanticTokenType> {
    vec![
        SemanticTokenType::VARIABLE,    // 0
        SemanticTokenType::PARAMETER,   // 1
        SemanticTokenType::FUNCTION,    // 2
        SemanticTokenType::METHOD,      // 3
        SemanticTokenType::PROPERTY,    // 4
        SemanticTokenType::TYPE,        // 5
        SemanticTokenType::STRING,      // 6
        SemanticTokenType::NUMBER,      // 7
        SemanticTokenType::KEYWORD,     // 8
        SemanticTokenType::CLASS,       // 9
        SemanticTokenType::INTERFACE,   // 10
        SemanticTokenType::ENUM,        // 11
        SemanticTokenType::ENUM_MEMBER, // 12
        SemanticTokenType::NAMESPACE,   // 13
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
const T_KEYWORD: u32 = 8;
const T_CLASS: u32 = 9;
const T_INTERFACE: u32 = 10;
const T_ENUM: u32 = 11;
const T_ENUM_MEMBER: u32 = 12;
#[allow(dead_code)] // reserved for `use std::…` import-path tokens
const T_NAMESPACE: u32 = 13;

/// `textDocument/semanticTokens/full` — every classifiable token in
/// the document.
pub fn tokens(doc: &Document) -> SemanticTokens {
    build(doc, None)
}

/// `textDocument/semanticTokens/range` — the tokens on any line that
/// falls inside `range`. Filtering is **line-granular**: a token on a
/// boundary line is kept regardless of its column, so the result is a
/// superset of the strict range (the client re-clips — the LSP spec
/// permits this). Shares the full walk and the UTF-16 encoding, so a
/// range request and a full request never disagree on a token's colour
/// or position.
pub fn tokens_in_range(doc: &Document, range: Range) -> SemanticTokens {
    build(doc, Some(range))
}

fn build(doc: &Document, range: Option<Range>) -> SemanticTokens {
    let Some(report) = &doc.report else {
        return SemanticTokens::default();
    };
    let Some(analysis) = &report.analysis else {
        return SemanticTokens::default();
    };
    let mut collector = TokenCollector {
        raw: Vec::new(),
        source: report.source_id,
        hir: &analysis.hir,
        rope: &doc.rope,
    };
    walk_hir_program(&mut collector, &analysis.hir);
    SemanticTokens {
        result_id: None,
        data: encode_tokens(&collector.raw, &report.source_map, range),
    }
}

/// Raw, pre-encoding token: byte span + token type. Converted to
/// delta-compressed LSP form by [`encode_tokens`].
struct RawToken {
    span: Span,
    ty: u32,
}

struct TokenCollector<'a> {
    raw: Vec<RawToken>,
    source: SourceId,
    hir: &'a HirProgram,
    rope: &'a Rope,
}

impl<'a> TokenCollector<'a> {
    fn push(&mut self, span: Span, ty: u32) {
        // Skip spans that aren't from the current document (synthetic
        // nodes carry `SourceId::ANONYMOUS`; cross-file nodes carry
        // a different source id).
        if span.source() != self.source || span.source().is_anonymous() {
            return;
        }
        self.raw.push(RawToken { span, ty });
    }

    /// Classify a user-defined `TypeId` into the most specific token
    /// type the legend offers — CLASS/INTERFACE/ENUM beat the
    /// generic TYPE so the editor's theme can colour them distinctly.
    fn type_token_for(&self, id: TypeId) -> u32 {
        match self.hir.types.get(id.0 as usize).map(|(_, d)| d) {
            Some(HirTypeDef::Class { .. }) => T_CLASS,
            Some(HirTypeDef::Interface { .. }) => T_INTERFACE,
            Some(HirTypeDef::Enum { .. }) => T_ENUM,
            _ => T_TYPE,
        }
    }

    /// `Type::Name` carries one span covering the whole path. Split
    /// it via the rope's `::` so the namespace and the leaf each get
    /// a distinct token (the leaf becomes ENUM_MEMBER when the
    /// namespace is an enum). Falls back to a single TYPE token when
    /// the rope slice doesn't look like a `::` path.
    fn push_scoped_path(&mut self, span: Span, namespace: TypeId, _leaf: &str) {
        let ns_token = self.type_token_for(namespace);
        let leaf_token = match self.hir.types.get(namespace.0 as usize).map(|(_, d)| d) {
            Some(HirTypeDef::Enum { .. }) => T_ENUM_MEMBER,
            _ => T_PROPERTY,
        };
        let start = span.start() as usize;
        let end = span.end() as usize;
        let Some(slice) = self.rope.get_byte_slice(start..end) else {
            self.push(span, ns_token);
            return;
        };
        let text = slice.to_string();
        let Some(sep_off) = text.find(crate::imports::PATH_SEP) else {
            self.push(span, ns_token);
            return;
        };
        let ns_span = Span::new(start as u32, (start + sep_off) as u32);
        let leaf_start = start + sep_off + crate::imports::PATH_SEP.len();
        let leaf_span = Span::new(leaf_start as u32, end as u32);
        self.push(ns_span, ns_token);
        self.push(leaf_span, leaf_token);
    }
}

impl<'a> HirVisit for TokenCollector<'a> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Local(_) => self.push(expr.span, T_VARIABLE),
            HirExprKind::Param(_) => self.push(expr.span, T_PARAMETER),
            HirExprKind::Global(_) => self.push(expr.span, T_VARIABLE),
            HirExprKind::Field(_) | HirExprKind::SafeField(_) => self.push(expr.span, T_PROPERTY),
            HirExprKind::Call(call) => match call.target {
                HirCallTarget::Function(_) | HirCallTarget::Builtin(_) => {
                    self.push(call.callee_span, T_FUNCTION)
                }
                HirCallTarget::Method { .. } | HirCallTarget::InterfaceMethod { .. } => {
                    self.push(call.callee_span, T_METHOD)
                }
                HirCallTarget::Constructor(class) => {
                    self.push(call.callee_span, self.type_token_for(class))
                }
                HirCallTarget::VectorBuiltin { .. } => self.push(call.callee_span, T_FUNCTION),
                HirCallTarget::Lambda(_) | HirCallTarget::Import(_) => {}
            },
            HirExprKind::StringLiteral(_) => self.push(expr.span, T_STRING),
            HirExprKind::IntLiteral(_) | HirExprKind::FloatLiteral(_) => {
                self.push(expr.span, T_NUMBER)
            }
            HirExprKind::BoolLiteral(_) | HirExprKind::NullLiteral => {
                self.push(expr.span, T_KEYWORD)
            }
            HirExprKind::CharLiteral(_) => self.push(expr.span, T_STRING),
            HirExprKind::This => self.push(expr.span, T_KEYWORD),
            HirExprKind::StructInit(s) => self.push(s.name_span, self.type_token_for(s.ty)),
            HirExprKind::ScopedPath { namespace, name } => {
                self.push_scoped_path(expr.span, *namespace, name)
            }
            HirExprKind::Cast(c) => {
                // `expr as Type` — colour the receiver via the
                // recursive walker; we don't try to extract the
                // `Type` span (no separate field on HirCastExpr).
                let _ = c;
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// Resolve each `RawToken` into `(line, character, length, type)`
/// via the SourceMap, then encode as delta-compressed LSP tokens.
///
/// Positions and length go through [`SourceMap::span_to_lsp_range`],
/// the one UTF-16-aware conversion the diagnostics path already uses —
/// so a multi-byte character before (or inside) a token shifts neither
/// its column nor its length. The wire format counts UTF-16 code units,
/// not bytes.
fn encode_tokens(
    raw: &[RawToken],
    source_map: &axle_diagnostics::SourceMap,
    window: Option<Range>,
) -> Vec<SemanticToken> {
    let mut resolved: Vec<(u32, u32, u32, u32)> = Vec::with_capacity(raw.len());
    for t in raw {
        let range = match source_map.span_to_lsp_range(t.span) {
            Some(r) => r,
            None => continue,
        };
        // Require single-line tokens — LSP's delta format can't
        // encode multi-line tokens directly.
        if range.start.line != range.end.line {
            continue;
        }
        let line = range.start.line;
        // For a range request, keep only tokens on a line inside the
        // requested window (inclusive of both endpoints).
        if let Some(w) = window {
            if line < w.start.line || line > w.end.line {
                continue;
            }
        }
        let character = range.start.character;
        let length = range.end.character.saturating_sub(range.start.character);
        if length == 0 {
            continue;
        }
        resolved.push((line, character, length, t.ty));
    }
    resolved.sort_by_key(|r| (r.0, r.1));
    // Drop duplicates produced by overlapping HIR nodes that share
    // the same source span (e.g. a method call that surfaces both
    // `Method` and the receiver under the same `callee_span` after
    // sema-side rewrites).
    resolved.dedup_by_key(|r| (r.0, r.1, r.2));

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
