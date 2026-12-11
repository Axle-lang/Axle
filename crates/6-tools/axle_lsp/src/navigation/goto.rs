//! `textDocument/definition` handler.
//!
//! Cursor → [`HirNodeId`] via [`SpanIndex`] → the expression at that
//! node → the span of whatever the expression refers to. Each arm
//! below covers one `HirExprKind` that can reasonably be "navigated
//! to". Unsupported variants return `None` (LSP convention).

use tower_lsp::lsp_types::{Location, Position, Url};

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId, ParamId, TypeId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
use axle_hir::visitor::{walk_hir_expr, walk_hir_program, HirVisit};

use super::references::classify_cursor;
use super::unit_view::UnitView;
use crate::session::conversions::position_to_offset;
use crate::session::document::Document;

/// Compute a single `Location` that the cursor at `position` resolves to.
pub fn definition_at(doc: &Document, uri: &Url, position: Position) -> Option<Location> {
    // Go-to-definition maps the cursor's byte offset to a node, so it reads
    // the current analysis only — a stale last-good HIR would resolve that
    // offset against a rope it never measured.
    let (report, analysis) = doc.current_analysis()?;
    let unit = UnitView::of_report(report)?;
    let offset = position_to_offset(&doc.rope, position)?;
    let node = analysis
        .span_index
        .smallest_enclosing(report.source_id, offset)?;
    let (expr, enclosing) = find_expr_with_fn(unit.hir, node)?;
    let span = unit.definition_span(&expr, enclosing)?;
    // The stamped span is the declaration's first token (`fn`, `let`, `class`);
    // landing on the name keeps the client's underline and preview on the
    // identifier rather than on the keyword.
    let name_span = match is_trait_method_call(&expr) {
        true => None,
        false => {
            classify_cursor(unit.hir, node).and_then(|target| target.declaration_name_span(&unit))
        }
    };
    unit.location_of(name_span.unwrap_or(span), uri)
}

/// A trait-method call navigates to the method contract, which has no name
/// span of its own to narrow to.
fn is_trait_method_call(expr: &HirExpr) -> bool {
    matches!(
        &expr.kind,
        HirExprKind::Call(call) if matches!(call.target, HirCallTarget::TraitMethod { .. })
    )
}

impl UnitView<'_> {
    /// The span of whatever `expr` refers to; the declaration head span is
    /// stamped on the `HirTypeDef` by sema, so a type lands on its
    /// `class Foo` / `struct Bar` line rather than the first member.
    fn definition_span(&self, expr: &HirExpr, enclosing: Option<&HirFunction>) -> Option<Span> {
        use HirExprKind::*;
        match &expr.kind {
            Local(id) => enclosing.and_then(|f| local_span(f, *id)),
            Param(id) => enclosing.and_then(|f| param_span(f, *id)),
            Call(call) => self.call_target_span(&call.target),
            Field(f) => self.field_span(f.origin, f.index),
            StructInit(s) => self.hir.type_def_span(s.ty),
            ScopedPath { namespace, .. } => self.hir.type_def_span(*namespace),
            Cast(c) => self.type_head_span(&c.to),
            TypeCheck(tc) => self.hir.type_def_span(tc.against),
            // Nothing meaningful to navigate to for literals, operators,
            // control flow, allocations, etc.
            _ => None,
        }
    }

    fn call_target_span(&self, target: &HirCallTarget) -> Option<Span> {
        use HirCallTarget::*;
        match target {
            Function(id) => self.hir.functions.get(id.0 as usize).map(|f| f.span),
            Method { class, .. } => self.hir.type_def_span(*class),
            TraitMethod {
                trait_id,
                method_index,
            } => {
                // Navigate to the specific method contract span when available;
                // fall back to the trait head so goto always lands somewhere.
                self.hir
                    .types
                    .get(trait_id.0 as usize)
                    .and_then(|(_, def)| match def {
                        HirTypeDef::Trait { methods, .. } => {
                            methods.get(*method_index as usize).map(|m| m.span)
                        }
                        _ => None,
                    })
                    .or_else(|| self.hir.type_def_span(*trait_id))
            }
            Constructor(id) => self.hir.type_def_span(*id),
            Builtin(_) | VectorBuiltin { .. } | Indirect(_) | Import(_) => None,
        }
    }

    fn field_span(&self, class: TypeId, index: u32) -> Option<Span> {
        let (_, def) = self.hir.types.get(class.0 as usize)?;
        def.declared_fields().get(index as usize).map(|f| f.span)
    }

    fn type_head_span(&self, ty: &HirType) -> Option<Span> {
        match ty {
            HirType::User(id) => self.hir.type_def_span(*id),
            _ => None,
        }
    }
}

fn local_span(f: &HirFunction, id: LocalId) -> Option<Span> {
    f.locals.iter().find(|l| l.id == id).map(|l| l.span)
}

fn param_span(f: &HirFunction, id: ParamId) -> Option<Span> {
    f.params.iter().find(|p| p.id == id).map(|p| p.span)
}

/// Locate the `HirExpr` matching `target` and the function that
/// encloses it (if any). Returning both lets callers resolve `Local`
/// and `Param` references against their declaring function.
pub(crate) fn find_expr_with_fn(
    hir: &HirProgram,
    target: HirNodeId,
) -> Option<(HirExpr, Option<&HirFunction>)> {
    let mut v = Finder {
        target,
        found: None,
        fn_of_match: None,
        current_fn: None,
    };
    walk_hir_program(&mut v, hir);
    let found = v.found?;
    let enclosing = v
        .fn_of_match
        .and_then(|fid| hir.functions.get(fid.0 as usize));
    Some((found, enclosing))
}

struct Finder {
    target: HirNodeId,
    found: Option<HirExpr>,
    fn_of_match: Option<axle_hir_core::ids::FunctionId>,
    current_fn: Option<axle_hir_core::ids::FunctionId>,
}

impl HirVisit for Finder {
    fn visit_function(&mut self, f: &HirFunction) {
        let prev = self.current_fn.replace(f.id);
        axle_hir::visitor::walk_hir_function(self, f);
        self.current_fn = prev;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found.is_some() {
            return;
        }
        if expr.id == self.target {
            self.found = Some(expr.clone());
            self.fn_of_match = self.current_fn;
            return;
        }
        walk_hir_expr(self, expr);
    }
}
