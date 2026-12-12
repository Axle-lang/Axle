//! Type-symbol reference collection for rename / references.
//!
//! Renaming a type must rewrite far more than the `class Foo` head: every
//! `new Foo()`, `Foo { … }`, `x as Foo`, `x is Foo`, `Foo::Variant`, and
//! every `: Foo` annotation on a local, parameter, field, return type, or
//! base clause. The expression occurrences are recovered from the HIR exprs
//! that *name* a type; the `: Foo` annotations carry no HIR span of their
//! own, so each declaration's source region is re-lexed and the type
//! identifier recovered by name. Every span is de-duplicated, so an
//! occurrence two scans both see is rewritten exactly once.
//!
//! Precision rests on Axle's surface convention that a type spelling is
//! PascalCase and a binding camelCase: a region scan accepts an identifier
//! token only when it equals the target type's bare name, so a same-named
//! local in the scanned region would be a false positive — a documented
//! edge the convention makes unreachable in practice.

use axle_diagnostics::{SourceId, Span};
use axle_hir_core::ids::TypeId;

use axle_hir::expr::HirExpr;
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr, walk_hir_program, HirVisit};

use axle_lexer::Token;

use super::unit_view::UnitView;

/// Source window re-lexed before a function body to recover the signature's
/// parameter / return-type annotations (no HIR span names them directly).
const SIG_WINDOW: usize = 512;
/// Source window re-lexed after a type's name to recover its base / trait
/// clause (`class D : Base implements I`).
const HEAD_WINDOW: usize = 256;
/// Source window appended to an occurrence span when locating the type
/// identifier. An allocation's HIR span covers only the `new` keyword — the
/// `C` in `new C()` sits just past it — so the search reaches a little beyond
/// the span's end to land on the name.
const OCC_WINDOW: usize = 64;

impl UnitView<'_> {
    /// Every source span that refers to type `target`: the declaration head
    /// (when `include_declaration`), each expression occurrence, and each `:
    /// Foo` annotation recovered from the declarations that bear one. Spans are
    /// de-duplicated so a rename rewrites each occurrence once.
    pub(crate) fn type_spans(&self, target: TypeId, include_declaration: bool) -> Vec<Span> {
        let hir = self.hir;
        let Some(name) = type_short_name(hir, target) else {
            return Vec::new();
        };
        let mut spans = Vec::new();

        let mut occ = OccCollector {
            target,
            name: &name,
            unit: *self,
            spans: Vec::new(),
        };
        walk_hir_program(&mut occ, hir);
        spans.extend(occ.spans);

        for f in &hir.functions {
            self.scan_before(f.body.span, SIG_WINDOW, &name, &mut spans);
            for l in &f.locals {
                self.scan_span(l.span, &name, &mut spans);
            }
        }
        for (tid, def) in &hir.types {
            if let Some(head) = hir.type_def_span(*tid) {
                self.scan_after(head, HEAD_WINDOW, &name, &mut spans);
            }
            for field in def.declared_fields() {
                self.scan_span(field.span, &name, &mut spans);
            }
        }

        if include_declaration {
            if let Some(decl) = self.type_name_span(target) {
                spans.push(decl);
            }
        }
        dedup_spans(&mut spans);
        spans
    }

    /// The span of a type's declaration identifier (`Foo` in `class Foo`),
    /// narrowed from the stamped declaration head. `None` for a stdlib /
    /// generated type with no source location.
    pub(crate) fn type_name_span(&self, target: TypeId) -> Option<Span> {
        let raw = self.hir.type_def_span(target)?;
        let name = type_short_name(self.hir, target)?;
        // The stamped head span can cover the `class` / `struct` keyword rather
        // than the identifier, so the name is searched for forward from its start
        // — never narrowed to the keyword text.
        let end = raw
            .end()
            .max(raw.start().saturating_add(HEAD_WINDOW as u32));
        self.ident_spans(raw.source(), raw.start(), end, &name)
            .into_iter()
            .next()
    }
}

/// The user [`TypeId`] whose bare name is `word` and whose declaration lives
/// in user source. Lets a rename trigger on a position that carries no HIR
/// node of its own — a `: T` annotation, the `class T` head, or the `T` of a
/// `new T()` (whose allocation node spans only the `new` keyword). `None` for
/// a non-type word or a stdlib / generated type.
pub(crate) fn type_by_name(hir: &HirProgram, name: &str) -> Option<TypeId> {
    hir.types.iter().find_map(|(tid, _)| {
        let in_user_source = hir
            .type_def_span(*tid)
            .is_some_and(|s| !s.source().is_anonymous());
        let matches = type_short_name(hir, *tid).as_deref() == Some(name);
        (in_user_source && matches).then_some(*tid)
    })
}

/// The bare, un-qualified, un-parameterised name of a user type
/// (`Box` for `mathx::Box<i32>`), or `None` when it isn't registered.
pub(crate) fn type_short_name(hir: &HirProgram, id: TypeId) -> Option<String> {
    let (_, def) = hir.types.get(id.0 as usize)?;
    let short = bare_name(def.name());
    (!short.is_empty()).then(|| short.to_string())
}

/// `Box` for `mathx::Box<i32>`: the generic arguments are cut first so a
/// qualified argument (`Box<mathx::Item>`) cannot lend its own path to the name.
pub(crate) fn bare_name(full: &str) -> &str {
    let head = full.split('<').next().unwrap_or(full);
    head.rsplit([':', '.']).next().unwrap_or(head).trim()
}

/// Collects expression-level occurrences of a type name. Each occurrence's
/// span is narrowed to the type identifier within the expression's text —
/// the operands of `x as Foo` / `new Foo(x)` are camelCase, so the first
/// `Foo` token is the type spelling, never an operand.
struct OccCollector<'a> {
    target: TypeId,
    name: &'a str,
    unit: UnitView<'a>,
    spans: Vec<Span>,
}

impl HirVisit for OccCollector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if expr.named_type_id() == Some(self.target) {
            let end = expr.span.end().saturating_add(OCC_WINDOW as u32);
            if let Some(s) = self
                .unit
                .ident_spans(expr.span.source(), expr.span.start(), end, self.name)
                .into_iter()
                .next()
            {
                self.spans.push(s);
            }
        }
        walk_hir_expr(self, expr);
    }
}

impl UnitView<'_> {
    /// Every identifier token equal to `name` in the source byte range
    /// `[start, end)` of `source`. The single lexer-backed primitive the
    /// region scanners and the narrowers are built on.
    fn ident_spans(&self, source: SourceId, start: u32, end: u32, name: &str) -> Vec<Span> {
        self.tokens_in(source, start as usize, end as usize)
            .into_iter()
            .filter_map(|t| match &t.token {
                Token::Identifier(n) if n == name => Some(t.span),
                _ => None,
            })
            .collect()
    }

    /// Append every `name` occurrence inside `span`'s source text to `out`.
    fn scan_span(&self, span: Span, name: &str, out: &mut Vec<Span>) {
        out.extend(self.ident_spans(span.source(), span.start(), span.end(), name));
    }

    /// Append every `name` occurrence in the `window`-byte region ending at
    /// `anchor`'s start — the signature that precedes a function body.
    fn scan_before(&self, anchor: Span, window: usize, name: &str, out: &mut Vec<Span>) {
        let end = anchor.start();
        let start = (end as usize).saturating_sub(window) as u32;
        out.extend(self.ident_spans(anchor.source(), start, end, name));
    }

    /// Append every `name` occurrence in the `window`-byte region starting at
    /// `anchor`'s end — the base / trait clause that follows a type name.
    fn scan_after(&self, anchor: Span, window: usize, name: &str, out: &mut Vec<Span>) {
        let start = anchor.end();
        let end = start.saturating_add(window as u32);
        out.extend(self.ident_spans(anchor.source(), start, end, name));
    }
}

/// Sort + de-duplicate by `(source, start, end)`, so an occurrence a region
/// scan and the expression walk both produced collapses to one edit.
fn dedup_spans(spans: &mut Vec<Span>) {
    spans.sort_by_key(|s| (s.source().0, s.start(), s.end()));
    spans.dedup_by_key(|s| (s.source().0, s.start(), s.end()));
}
