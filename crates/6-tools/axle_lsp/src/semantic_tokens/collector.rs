//! The token collector — walks the HIR plus the program's type table,
//! pushing one [`RawToken`] per classifiable span.
//!
//! Span filtering, the kind-classification helpers, and the `::`-path
//! splitters live here; the per-expression and per-declaration colouring
//! delegate to [`super::exprs`] / [`super::decls`]. The collector owns no
//! semantic logic — it reads spans and kinds sema already stamped on the
//! HIR and maps them to legend indices.

use ropey::Rope;

use axle_diagnostics::{SourceId, Span};
use axle_hir::{
    walk_hir_expr, walk_hir_function, walk_hir_program, HirExpr, HirFunction, HirProgram,
    HirTypeDef, HirVisit, TypeId,
};

use super::legend::Tok;

/// Raw, pre-encoding token: byte span, token type, and modifier bitset.
/// Converted to delta-compressed LSP form by [`super::encode::encode_tokens`].
pub(super) struct RawToken {
    pub(super) span: Span,
    pub(super) ty: Tok,
    pub(super) mods: u32,
}

pub(super) struct TokenCollector<'a> {
    pub(super) raw: Vec<RawToken>,
    pub(super) source: SourceId,
    pub(super) hir: &'a HirProgram,
    pub(super) rope: &'a Rope,
}

impl<'a> TokenCollector<'a> {
    pub(super) fn new(source: SourceId, hir: &'a HirProgram, rope: &'a Rope) -> Self {
        Self {
            raw: Vec::new(),
            source,
            hir,
            rope,
        }
    }

    /// Push a token with no modifiers.
    pub(super) fn push(&mut self, span: Span, ty: Tok) {
        self.push_mod(span, ty, 0);
    }

    /// Push a token carrying `mods` (an OR of [`super::legend::Mod::bit`]).
    pub(super) fn push_mod(&mut self, span: Span, ty: Tok, mods: u32) {
        // Skip spans that aren't from the current document (synthetic
        // nodes carry `SourceId::ANONYMOUS`; cross-file nodes carry a
        // different source id).
        if span.source() != self.source || span.source().is_anonymous() {
            return;
        }
        self.raw.push(RawToken { span, ty, mods });
    }

    /// Classify a user-defined `TypeId` into the most specific token type
    /// the legend offers — CLASS / INTERFACE / ENUM beat the generic TYPE
    /// so the editor's theme can colour them distinctly.
    pub(super) fn type_token_for(&self, id: TypeId) -> Tok {
        match self.hir.types.get(id.0 as usize).map(|(_, d)| d) {
            Some(HirTypeDef::Class { .. } | HirTypeDef::Exception { .. }) => Tok::Class,
            Some(HirTypeDef::Trait { .. }) => Tok::Interface,
            Some(HirTypeDef::Enum { .. }) => Tok::Enum,
            _ => Tok::Type,
        }
    }

    /// Token type for a registered type named `name` (class / trait /
    /// enum / alias), or `None` when no such type exists — so the path
    /// head of `Foo::bar` is coloured by `Foo`'s actual kind.
    pub(super) fn named_type_token(&self, name: &str) -> Option<Tok> {
        self.hir
            .types
            .iter()
            .enumerate()
            .find_map(|(idx, (_, def))| {
                if crate::render::type_name(self.hir, TypeId::new(idx as u32)).as_deref()
                    != Some(name)
                {
                    return None;
                }
                Some(match def {
                    HirTypeDef::Class { .. } => Tok::Class,
                    HirTypeDef::Trait { .. } => Tok::Interface,
                    HirTypeDef::Enum { .. } => Tok::Enum,
                    _ => Tok::Type,
                })
            })
    }

    /// Emit token(s) for a call's `callee_span`. A static-path callee
    /// (`Console::print`) covers the whole `Type::method` span, so painting
    /// it as one function token mis-colours `Console` the same as `print`.
    /// Split at the last `::` instead: the type head gets its own kind
    /// colour (class / enum / trait) and the method leaf gets
    /// `leaf_ty`. A bare callee (`add`, `print`) has no `::`, so it emits a
    /// single `leaf_ty` token.
    pub(super) fn push_callee(&mut self, span: Span, leaf_ty: Tok) {
        let start = span.start() as usize;
        let end = span.end() as usize;
        let Some(text) = self.rope.get_byte_slice(start..end).map(|s| s.to_string()) else {
            self.push(span, leaf_ty);
            return;
        };
        let sep = crate::imports::PATH_SEP;
        let Some(off) = text.rfind(sep) else {
            self.push(span, leaf_ty);
            return;
        };
        // Carry the incoming span's `SourceId` onto both halves — `Span::new`
        // would stamp `SourceId::ANONYMOUS`, which `push` filters out, so the
        // split would silently emit no token at all.
        let sid = span.source();
        let head_ty = self.named_type_token(&text[..off]).unwrap_or(Tok::Class);
        self.push(
            Span::with_source(sid, start as u32, (start + off) as u32),
            head_ty,
        );
        let leaf_start = start + off + sep.len();
        self.push(
            Span::with_source(sid, leaf_start as u32, end as u32),
            leaf_ty,
        );
    }

    /// Emit the `property` token for a `receiver.field` access on the field
    /// **name** only. The Field HIR node's span covers the whole
    /// `receiver.field`; painting that span would overlap — and override —
    /// the receiver's own token (a `self` keyword, a coloured global), so the
    /// receiver renders in the property colour instead of its own. The field
    /// name is the trailing identifier run; the receiver colours itself
    /// through the recursive walk.
    pub(super) fn push_field(&mut self, span: Span, ty: Tok) {
        let start = span.start() as usize;
        let end = span.end() as usize;
        let Some(text) = self.rope.get_byte_slice(start..end).map(|s| s.to_string()) else {
            self.push(span, ty);
            return;
        };
        let name_len = text
            .bytes()
            .rev()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        // No trailing identifier, or the span is a bare name with no dotted
        // receiver to protect: colour it as-is.
        if name_len == 0 || name_len == text.len() {
            self.push(span, ty);
            return;
        }
        let name_start = end - name_len;
        self.push(
            Span::with_source(span.source(), name_start as u32, end as u32),
            ty,
        );
    }

    /// `Type::Name` carries one span covering the whole path. Split it via
    /// the rope's `::` so the namespace and the leaf each get a distinct
    /// token (the leaf becomes ENUM_MEMBER when the namespace is an enum).
    /// Falls back to a single TYPE token when the rope slice doesn't look
    /// like a `::` path.
    pub(super) fn push_scoped_path(&mut self, span: Span, namespace: TypeId) {
        let ns_token = self.type_token_for(namespace);
        let leaf_token = match self.hir.types.get(namespace.0 as usize).map(|(_, d)| d) {
            Some(HirTypeDef::Enum { .. }) => Tok::EnumMember,
            _ => Tok::Property,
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
        let sid = span.source();
        let ns_span = Span::with_source(sid, start as u32, (start + sep_off) as u32);
        let leaf_start = start + sep_off + crate::imports::PATH_SEP.len();
        let leaf_span = Span::with_source(sid, leaf_start as u32, end as u32);
        self.push(ns_span, ns_token);
        self.push(leaf_span, leaf_token);
    }
}

impl HirVisit for TokenCollector<'_> {
    fn visit_program(&mut self, program: &HirProgram) {
        // Definition sites first — type heads, fields, variants, globals —
        // then the body walk colours every use.
        super::decls::color_type_defs(self, program);
        super::decls::color_globals(self, program);
        walk_hir_program(self, program);
    }

    fn visit_function(&mut self, function: &HirFunction) {
        super::decls::color_function_decl(self, function);
        walk_hir_function(self, function);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        super::exprs::color_expr(self, expr);
        walk_hir_expr(self, expr);
    }
}
