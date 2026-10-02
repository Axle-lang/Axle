//! `textDocument/references` handler.
//!
//! Resolve the cursor to a definition kind (local / param / top-level
//! function) and walk the HIR to collect every expression that refers
//! to the same definition.
//!
//! O(n) per request. A real `ReferenceIndex` would cut this to
//! O(1) + O(uses) but requires the salsa phase; this implementation
//! is a full walk.

use tower_lsp::lsp_types::{Location, Position, Url};

use axle_diagnostics::{SourceMap, Span};
use axle_hir::{
    walk_hir_expr, walk_hir_program, FunctionId, HirCallTarget, HirExpr, HirExprKind, HirFunction,
    HirFunctionKind, HirNodeId, HirProgram, HirTypeDef, HirVisit, LocalId, MethodId, ParamId,
    TypeId,
};

use axle_lexer::Token;

use crate::conversions::{position_to_offset, to_tower_range};
use crate::document::Document;
use crate::{conversions, type_refs};

/// What a cursor resolves to. Only variants we can cross-reference
/// are tracked — opaque call targets (builtin, import, lambda)
/// aren't navigable as references in this pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefTarget {
    Local {
        fn_id: FunctionId,
        local: LocalId,
    },
    Param {
        fn_id: FunctionId,
        param: ParamId,
    },
    Function(FunctionId),
    /// A class method, keyed on its owning class + method id. Every
    /// `recv.m(…)` whose static call target is this `(class, method)`
    /// pair is an occurrence; the declaration is the method body's
    /// header (resolved via [`HirProgram::resolve_method`]).
    Method {
        class: TypeId,
        method: MethodId,
    },
    /// A struct / class field, keyed on its owning type + field index.
    /// Every `recv.field` access on that type is an occurrence; the field
    /// identifier span is recovered from the access span's text (the HIR
    /// field expr carries no name span of its own).
    Field {
        origin: TypeId,
        index: u32,
    },
    /// A user type (class / struct / trait / enum), keyed on its
    /// [`TypeId`]. Occurrences span the declaration head, every `new T()` /
    /// `T { … }` / `x as T` / `x is T` / `T::Variant`, and every `: T`
    /// annotation — collected by [`crate::type_refs`].
    Type(TypeId),
}

pub fn references_at(
    doc: &Document,
    uri: &Url,
    position: Position,
    include_declaration: bool,
) -> Option<Vec<Location>> {
    // References maps the cursor's byte offset to a node, so it reads the
    // current analysis only.
    let (report, analysis) = doc.current_analysis()?;
    let offset = position_to_offset(&doc.rope, position)?;
    let node = analysis
        .span_index
        .smallest_enclosing(report.source_id, offset)?;
    let target = classify_cursor(&analysis.hir, node)?;
    let spans = collect_reference_spans(
        &analysis.hir,
        &report.source_map,
        target,
        include_declaration,
    );
    let locations = spans
        .into_iter()
        .filter_map(|span| {
            Some(Location {
                // A reference may sit in another project file.
                uri: conversions::uri_for_source(&report.source_map, span.source())
                    .unwrap_or_else(|| uri.clone()),
                range: to_tower_range(report.source_map.span_to_lsp_range(span)?),
            })
        })
        .collect();
    Some(locations)
}

/// Classify the HIR expression at `node` into a navigable target.
/// Used by references + rename.
pub fn classify_cursor(hir: &HirProgram, node: HirNodeId) -> Option<RefTarget> {
    let mut f = CursorClassifier {
        target: node,
        result: None,
        current_fn: None,
    };
    walk_hir_program(&mut f, hir);
    f.result
}

struct CursorClassifier {
    target: HirNodeId,
    result: Option<RefTarget>,
    current_fn: Option<FunctionId>,
}

impl HirVisit for CursorClassifier {
    fn visit_function(&mut self, f: &HirFunction) {
        let prev = self.current_fn.replace(f.id);
        axle_hir::walk_hir_function(self, f);
        self.current_fn = prev;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.result.is_some() {
            return;
        }
        if expr.id == self.target {
            self.result = match &expr.kind {
                HirExprKind::Local(local) => self.current_fn.map(|fn_id| RefTarget::Local {
                    fn_id,
                    local: *local,
                }),
                HirExprKind::Param(param) => self.current_fn.map(|fn_id| RefTarget::Param {
                    fn_id,
                    param: *param,
                }),
                HirExprKind::Call(call) => match call.target {
                    HirCallTarget::Function(fid) => Some(RefTarget::Function(fid)),
                    HirCallTarget::Method { class, method } => {
                        Some(RefTarget::Method { class, method })
                    }
                    HirCallTarget::Constructor(id) => Some(RefTarget::Type(id)),
                    // A trait-method call navigates to the trait definition —
                    // the most meaningful single target for a dynamically
                    // dispatched call.
                    HirCallTarget::TraitMethod { trait_id, .. } => Some(RefTarget::Type(trait_id)),
                    HirCallTarget::Builtin(_)
                    | HirCallTarget::VectorBuiltin { .. }
                    | HirCallTarget::Indirect(_)
                    | HirCallTarget::Import(_) => None,
                },
                HirExprKind::Field(fe) | HirExprKind::SafeField(fe) => Some(RefTarget::Field {
                    origin: fe.origin,
                    index: fe.index,
                }),
                // Any expression that names a user type (`new T()`,
                // `T { … }`, `x as T`, `x is T`, `T::Variant`) resolves to a
                // rename-able type target.
                _ => type_refs::expr_type_target(expr).map(RefTarget::Type),
            };
            return;
        }
        walk_hir_expr(self, expr);
    }
}

/// Return every span that references `target`. `include_declaration`
/// prepends the definition's *name* span when `true`. `source_map`
/// supplies the file text the declaration span is narrowed against —
/// a raw declaration span covers the `let` statement / `fn` header, not
/// the identifier, so a rename must not rewrite the whole line.
pub fn collect_reference_spans(
    hir: &HirProgram,
    source_map: &SourceMap,
    target: RefTarget,
    include_declaration: bool,
) -> Vec<Span> {
    // A type's occurrences (annotations included) have no single HIR walk;
    // the dedicated collector unions the expression sites with the re-lexed
    // `: T` annotation regions.
    if let RefTarget::Type(id) = target {
        return type_refs::collect_type_spans(hir, source_map, id, include_declaration);
    }
    let mut collector = Collector {
        target,
        spans: Vec::new(),
        current_fn: None,
        source_map,
    };
    walk_hir_program(&mut collector, hir);
    if include_declaration {
        if let Some(decl) = declaration_span(hir, source_map, target) {
            collector.spans.insert(0, decl);
        }
    }
    collector.spans
}

/// Span of the *name identifier* of the binding / definition `target`
/// refers to. The raw HIR span of a local covers its whole `let`
/// statement and a function's covers its `fn` header, so each is
/// narrowed to the identifier via [`narrow_to_name`] against the file
/// text. `None` when the id is out of range.
pub fn declaration_span(
    hir: &HirProgram,
    source_map: &SourceMap,
    target: RefTarget,
) -> Option<Span> {
    let (raw, name) = match target {
        // A type's declaration head is already the identifier span (stamped
        // by sema); the dedicated collector narrows it.
        RefTarget::Type(id) => return type_refs::type_decl_name_span(hir, source_map, id),
        RefTarget::Local { fn_id, local } => {
            let f = hir.functions.get(fn_id.0 as usize)?;
            let l = f.locals.iter().find(|l| l.id == local)?;
            (l.span, l.name.as_str())
        }
        RefTarget::Param { fn_id, param } => {
            let f = hir.functions.get(fn_id.0 as usize)?;
            let p = f.params.iter().find(|p| p.id == param)?;
            (p.span, p.name.as_str())
        }
        RefTarget::Function(fid) => {
            let f = hir.functions.get(fid.0 as usize)?;
            (method_aware_raw(source_map, f), f.name.as_str())
        }
        RefTarget::Method { class, method } => {
            let f = hir.resolve_method(class, method)?;
            (method_aware_raw(source_map, f), f.name.as_str())
        }
        RefTarget::Field { origin, index } => {
            let (_, def) = hir.types.get(origin.0 as usize)?;
            let field = match def {
                HirTypeDef::Class { fields, .. }
                | HirTypeDef::Exception { fields, .. }
                | HirTypeDef::Struct { fields, .. } => fields.get(index as usize)?,
                _ => return None,
            };
            (field.span, field.name.as_str())
        }
    };
    Some(narrow_to_name(source_map, raw, name))
}

/// The span to anchor a function/method declaration on. An instance or
/// static method carries the **class** span as its `HirFunction.span` —
/// the AST records no per-method position — so narrowing forward from it
/// lands on the class header, and every method of a large class stacks
/// there. The method's body span, in contrast, sits at the method itself;
/// recover the `fn <name>` head by scanning back from it. Free functions
/// already carry their own span and pass straight through.
fn method_aware_raw(source_map: &SourceMap, f: &HirFunction) -> Span {
    if matches!(
        f.kind,
        HirFunctionKind::Method { .. } | HirFunctionKind::StaticMethod { .. }
    ) {
        let short = f.name.rsplit([':', '.']).next().unwrap_or(&f.name);
        if let Some(s) = method_name_span_before_body(source_map, f.body.span, short) {
            return s;
        }
    }
    f.span
}

/// Find the `fn <name>` head in the bounded source window immediately
/// preceding a method's body, returning the name identifier's span. `None`
/// when the file text / tokens aren't available or the head isn't in the
/// window (a no-body `abstract`/`extern "C"` method, a signature longer than
/// the window) — the caller then falls back to the raw span.
fn method_name_span_before_body(source_map: &SourceMap, body: Span, short: &str) -> Option<Span> {
    const WINDOW: usize = 512;
    let file = source_map.file(body.source())?;
    let body_start = body.start() as usize;
    let win_start = body_start.saturating_sub(WINDOW);
    let slice = file.text.get(win_start..body_start)?;
    let toks = axle_lexer::tokenize(slice).ok()?;
    // The head is the LAST `fn <name>` before the body: methods don't nest,
    // so a closer match is this method's own head, not an enclosing one.
    let mut found = None;
    for pair in toks.windows(2) {
        if matches!(&pair[0].token, Token::Fn) {
            if let Token::Identifier(n) = &pair[1].token {
                if n == short {
                    found = Some(Span::with_source(
                        body.source(),
                        win_start as u32 + pair[1].span.start(),
                        win_start as u32 + pair[1].span.end(),
                    ));
                }
            }
        }
    }
    found
}

/// The `.field` identifier span inside a field-access span. The access
/// span covers `receiver.field`; the field name is the *last* identifier
/// token in it (the receiver may itself end in an identifier, e.g.
/// `a.b.c`). Falls back to the whole span when the text isn't available.
fn field_name_span(source_map: &SourceMap, access: Span) -> Span {
    let Some(file) = source_map.file(access.source()) else {
        return access;
    };
    let (start, end) = (access.start() as usize, access.end() as usize);
    let Some(slice) = file.text.get(start..end) else {
        return access;
    };
    let Ok(toks) = axle_lexer::tokenize(slice) else {
        return access;
    };
    match toks
        .iter()
        .rev()
        .find(|t| matches!(&t.token, Token::Identifier(_)))
    {
        Some(t) => Span::with_source(
            access.source(),
            start as u32 + t.span.start(),
            start as u32 + t.span.end(),
        ),
        None => access,
    }
}

/// Narrow a declaration's raw span to the first identifier token spelled
/// `name`, re-lexing a window from the span start. Falls back to the raw
/// span when the file text or token isn't available — a slightly-wide
/// highlight beats none. Mirrors the binding-name recovery the semantic
/// token layer does for the same raw-span shapes.
fn narrow_to_name(source_map: &SourceMap, raw: Span, name: &str) -> Span {
    const WINDOW: usize = 256;
    let Some(file) = source_map.file(raw.source()) else {
        return raw;
    };
    // A method's HIR name is qualified (`C.inc` / `C::inc`); match the
    // final segment, the bare identifier that appears in the source.
    let short = name.rsplit([':', '.']).next().unwrap_or(name);
    let start = raw.start() as usize;
    let end = (start + WINDOW).min(file.text.len());
    let Some(slice) = file.text.get(start..end) else {
        return raw;
    };
    let Ok(toks) = axle_lexer::tokenize(slice) else {
        return raw;
    };
    match toks
        .iter()
        .find(|t| matches!(&t.token, Token::Identifier(n) if n == short))
    {
        Some(t) => Span::with_source(
            raw.source(),
            start as u32 + t.span.start(),
            start as u32 + t.span.end(),
        ),
        None => raw,
    }
}

struct Collector<'a> {
    target: RefTarget,
    spans: Vec<Span>,
    current_fn: Option<FunctionId>,
    source_map: &'a SourceMap,
}

impl HirVisit for Collector<'_> {
    fn visit_function(&mut self, f: &HirFunction) {
        let prev = self.current_fn.replace(f.id);
        axle_hir::walk_hir_function(self, f);
        self.current_fn = prev;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match (&self.target, &expr.kind) {
            (RefTarget::Local { fn_id, local }, HirExprKind::Local(lid))
                if self.current_fn == Some(*fn_id) && lid == local =>
            {
                self.spans.push(expr.span);
            }
            (RefTarget::Param { fn_id, param }, HirExprKind::Param(pid))
                if self.current_fn == Some(*fn_id) && pid == param =>
            {
                self.spans.push(expr.span);
            }
            (RefTarget::Function(fid), HirExprKind::Call(call)) => {
                if matches!(call.target, HirCallTarget::Function(cid) if cid == *fid) {
                    // The callee identifier span only — not `expr.span`,
                    // which spans the whole `f(args)` call.
                    self.spans.push(call.callee_span);
                }
            }
            (RefTarget::Method { class, method }, HirExprKind::Call(call)) => {
                if matches!(call.target, HirCallTarget::Method { class: c, method: m } if c == *class && m == *method)
                {
                    self.spans.push(call.callee_span);
                }
            }
            (RefTarget::Field { origin, index }, HirExprKind::Field(fe))
            | (RefTarget::Field { origin, index }, HirExprKind::SafeField(fe))
                if fe.origin == *origin && fe.index == *index =>
            {
                // The HIR field expr carries no name span; recover the
                // trailing `.field` identifier from the access span's text.
                self.spans.push(field_name_span(self.source_map, expr.span));
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// Helper used by rename — materialise the Locations for a target.
pub fn locations_for(
    hir: &HirProgram,
    source_map: &SourceMap,
    uri: &Url,
    target: RefTarget,
    include_declaration: bool,
) -> Vec<Location> {
    collect_reference_spans(hir, source_map, target, include_declaration)
        .into_iter()
        .filter_map(|span| {
            Some(Location {
                uri: uri.clone(),
                range: to_tower_range(source_map.span_to_lsp_range(span)?),
            })
        })
        .collect()
}
