//! `textDocument/references` handler.
//!
//! Resolve the cursor to a definition kind (local / param / function /
//! method / field / type) and walk the HIR to collect every expression that
//! refers to the same definition ([`super::reference_collector`] for the
//! non-type kinds, [`super::type_refs`] for types).
//!
//! O(n) per request: each request is a full walk of the program.

use tower_lsp::lsp_types::{Location, Position, Url};

use axle_diagnostics::{SourceMap, Span};
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, MethodId, ParamId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::visitor::{walk_hir_expr, walk_hir_program, HirVisit};

use axle_lexer::Token;

use super::reference_collector::ClosureEnvs;
use super::unit_view::UnitView;
use crate::session::conversions::{position_to_offset, to_tower_range};
use crate::session::document::Document;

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
    /// annotation — collected by [`super::type_refs`].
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
    let unit = UnitView::of_report(report)?;
    let offset = position_to_offset(&doc.rope, position)?;
    let node = analysis
        .span_index
        .smallest_enclosing(report.source_id, offset)?;
    let target = classify_cursor(unit.hir, node)?;
    // A reference may sit in another project file; `location_of` resolves the
    // URI from the span's own source.
    let locations = target
        .reference_spans(&unit, include_declaration)
        .into_iter()
        .filter_map(|span| unit.location_of(span, uri))
        .collect();
    Some(locations)
}

/// Classify the HIR expression at `node` into a navigable target.
/// Used by references + rename.
pub fn classify_cursor(hir: &HirProgram, node: HirNodeId) -> Option<RefTarget> {
    let mut f = CursorClassifier {
        hir,
        target: node,
        result: None,
        current_fn: None,
    };
    walk_hir_program(&mut f, hir);
    f.result
}

struct CursorClassifier<'a> {
    hir: &'a HirProgram,
    target: HirNodeId,
    result: Option<RefTarget>,
    current_fn: Option<FunctionId>,
}

impl HirVisit for CursorClassifier<'_> {
    fn visit_function(&mut self, f: &HirFunction) {
        let prev = self.current_fn.replace(f.id);
        axle_hir::visitor::walk_hir_function(self, f);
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
                HirExprKind::FnValue(fid) => Some(RefTarget::Function(*fid)),
                // A binding read inside a lambda body is an environment slot;
                // the closure's capture list names the enclosing binding.
                HirExprKind::EnvCapture(slot) => self
                    .current_fn
                    .and_then(|inside| ClosureEnvs::of(self.hir).captured_by(inside, *slot)),
                // Any expression that names a user type (`new T()`,
                // `T { … }`, `x as T`, `x is T`, `T::Variant`) resolves to a
                // rename-able type target.
                _ => expr.named_type_id().map(RefTarget::Type),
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
    target.reference_spans(&UnitView { hir, source_map }, include_declaration)
}

/// Span of the *name identifier* of the binding / definition `target`
/// refers to. `None` when the id is out of range or the identifier cannot be
/// located — never the raw span, which would stand for a whole statement or,
/// for a method, the enclosing class. See [`RefTarget::declaration_name_span`].
pub fn declaration_span(
    hir: &HirProgram,
    source_map: &SourceMap,
    target: RefTarget,
) -> Option<Span> {
    target.declaration_name_span(&UnitView { hir, source_map })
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

impl RefTarget {
    /// Every span that references the target; `include_declaration` prepends
    /// the definition's name span.
    pub(crate) fn reference_spans(
        &self,
        unit: &UnitView<'_>,
        include_declaration: bool,
    ) -> Vec<Span> {
        // A type's occurrences (annotations included) have no single HIR walk;
        // the dedicated collector unions the expression sites with the re-lexed
        // `: T` annotation regions.
        if let RefTarget::Type(id) = *self {
            return unit.type_spans(id, include_declaration);
        }
        let name = self.name_in(unit.hir);
        let mut spans = self.uses_in(unit, name.as_deref());
        if include_declaration {
            if let Some(decl) = self.declaration_name_span(unit) {
                spans.insert(0, decl);
            }
        }
        spans
    }

    /// Span of the *name identifier* of the definition the target refers to.
    ///
    /// The raw HIR span of a local covers its whole `let` statement and a
    /// function's covers its `fn` header, so each is narrowed to the
    /// identifier by [`UnitView::narrow_to_name`] against the file text.
    pub(crate) fn declaration_name_span(&self, unit: &UnitView<'_>) -> Option<Span> {
        let hir = unit.hir;
        let (raw, name) = match *self {
            // A type's declaration head is already the identifier span (stamped
            // by sema); the dedicated collector narrows it.
            RefTarget::Type(id) => return unit.type_name_span(id),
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
                (unit.method_aware_raw(f)?, f.name.as_str())
            }
            RefTarget::Method { class, method } => {
                let f = hir.resolve_method(class, method)?;
                (unit.method_aware_raw(f)?, f.name.as_str())
            }
            RefTarget::Field { origin, index } => {
                let (_, def) = hir.types.get(origin.0 as usize)?;
                let field = def.declared_fields().get(index as usize)?;
                (field.span, field.name.as_str())
            }
        };
        unit.narrow_to_name(raw, name)
    }
}

impl UnitView<'_> {
    /// The span to anchor a function/method declaration on. An instance or
    /// static method carries the **class** span as its `HirFunction.span` —
    /// the AST records no per-method position — so narrowing forward from it
    /// lands on the class header, and every method of a large class stacks
    /// there. The method's body span, in contrast, sits at the method itself;
    /// recover the `fn <name>` head by scanning back from it. Free functions
    /// already carry their own span and pass straight through. `None` for a
    /// method whose head cannot be found — never the class span.
    fn method_aware_raw(&self, f: &HirFunction) -> Option<Span> {
        match f.kind {
            HirFunctionKind::Method { .. } | HirFunctionKind::StaticMethod { .. } => {
                self.method_name_span_before_body(f.body.span, naming::short_method_name(&f.name))
            }
            _ => Some(f.span),
        }
    }

    /// Find the `fn <name>` head in the bounded source window immediately
    /// preceding a method's body, returning the name identifier's span. `None`
    /// when the head isn't in the window (a no-body `abstract`/`extern "C"`
    /// method, a signature longer than the window).
    fn method_name_span_before_body(&self, body: Span, short: &str) -> Option<Span> {
        const WINDOW: usize = 512;
        let body_start = body.start() as usize;
        let tokens = self.tokens_in(body.source(), body_start.saturating_sub(WINDOW), body_start);
        // The head is the LAST `fn <name>` before the body: methods don't nest,
        // so a closer match is this method's own head, not an enclosing one.
        tokens
            .windows(2)
            .filter_map(|pair| match pair {
                [head, name] if matches!(head.token, Token::Fn) => match &name.token {
                    Token::Identifier(n) if n == short => Some(name.span),
                    _ => None,
                },
                _ => None,
            })
            .next_back()
    }

    /// Narrow a declaration's raw span to the first identifier token spelled
    /// `name`, re-lexing a window from the span start. `None` when no such token
    /// lexes inside the window: the raw span stands for a whole statement (or a
    /// class), and offering it as the name would make a rename rewrite all of it.
    fn narrow_to_name(&self, raw: Span, name: &str) -> Option<Span> {
        const WINDOW: usize = 256;
        // A method's HIR name is qualified (`C.inc` / `C::inc`); match the
        // final segment, the bare identifier that appears in the source.
        let short = naming::short_method_name(name);
        let start = raw.start() as usize;
        self.tokens_in(raw.source(), start, start.saturating_add(WINDOW))
            .into_iter()
            .find(|t| matches!(&t.token, Token::Identifier(n) if n == short))
            .map(|t| t.span)
    }
}
