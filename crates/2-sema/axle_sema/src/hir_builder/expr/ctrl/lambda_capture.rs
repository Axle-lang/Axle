//! Capture collection, Stage-1 rejection, and body rewriting for a
//! capturing lambda — the algorithmic core [`super::lambda::check`] drives.
//!
//! - [`scan_captures`] walks a lambda body and records the ordered,
//!   de-duplicated set of enclosing bindings it reads (first-seen order =
//!   environment field order), whether it reads `self`, and whether it
//!   writes a captured binding.
//! - [`reject_capture`] enforces the Stage-1 subset (by-value scalars, no
//!   `self`, no nested capture, no writes) and emits the pointed
//!   diagnostic.
//! - [`rewrite_body_captures`] maps every captured read in the hoisted body
//!   to an [`HirExprKind::EnvCapture`] leaf.

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir::visitor::{walk_hir_expr, walk_hir_expr_mut, walk_hir_lvalue, HirVisit, HirVisitMut};
use axle_hir::{
    CaptureSource, HirBlock, HirExpr, HirExprKind, HirLValue, HirType, LocalId, ParamId,
};

use crate::error::SemanticError;
use crate::hir_builder::ctx::function_ctx::FunctionCtx;
use crate::hir_builder::ctx::LowerCtx;

/// Whether a lambda is written inside another lambda's body.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LambdaNesting {
    Outermost,
    /// A capturing closure nested in another is refused (E0700).
    Nested,
}

/// Where a lambda's own parameter and local ids begin.
///
/// Every id the lambda mints is at or above these marks, so a referenced
/// `Param` / `Local` below one belongs to an enclosing scope: a capture.
#[derive(Clone, Copy)]
pub(super) struct OuterBindings {
    first_param: ParamId,
    first_local: LocalId,
}

impl OuterBindings {
    /// The marks as they stand before the lambda mints anything.
    pub(super) fn before_lambda(fn_ctx: &FunctionCtx) -> Self {
        Self {
            first_param: ParamId::from(fn_ctx.next_param_id.high_water()),
            first_local: LocalId::from(fn_ctx.next_local_id.high_water()),
        }
    }

    /// `true` when `id` was minted by the lambda, not by an enclosing scope.
    pub(super) fn owns_local(self, id: LocalId) -> bool {
        id >= self.first_local
    }

    fn encloses_param(self, id: ParamId) -> bool {
        id < self.first_param
    }

    fn encloses_local(self, id: LocalId) -> bool {
        id < self.first_local
    }
}

/// One captured enclosing binding: its source and the type of the value
/// read (which becomes the environment field type).
pub(super) struct CaptureInfo {
    pub(super) source: CaptureSource,
    pub(super) ty: HirType,
}

/// The result of scanning a lambda body for the enclosing bindings it
/// touches: the ordered unique captures, whether it reads `self`, and
/// whether it writes any captured binding.
pub(super) struct CaptureScanResult {
    pub(super) captures: Vec<CaptureInfo>,
    pub(super) captures_self: bool,
    pub(super) writes_capture: bool,
}

/// Scan a lambda body for the enclosing bindings it touches. A `Local` /
/// `Param` whose id is below the pre-lambda high-water mark belongs to an
/// enclosing scope. A nested lambda is a leaf (`FnValue` / `Closure` /
/// `Lambda`), so this scan never descends into another lambda's body.
pub(super) fn scan_captures(body: &HirBlock, outer: OuterBindings) -> CaptureScanResult {
    let mut scan = CaptureScan {
        outer,
        captures: Vec::new(),
        seen: HashSet::new(),
        captures_self: false,
        writes_capture: false,
    };
    scan.visit_block(body);
    CaptureScanResult {
        captures: scan.captures,
        captures_self: scan.captures_self,
        writes_capture: scan.writes_capture,
    }
}

/// Reject a capturing lambda that steps outside the supported subset,
/// returning `Some(error_node)` when it does. Checks, in order: capturing
/// `self` or a nested capturing closure (E0700), writing to a captured
/// binding (E0733), and capturing an owning / non-scalar value (E0731).
/// A `Shared<T>` capture is co-owned into the environment and is allowed
/// (its refcount is balanced by escape / drop-insertion), so it is exempt
/// from the by-value-scalar restriction.
pub(super) fn reject_capture(
    ctx: &mut LowerCtx,
    scan: &CaptureScanResult,
    nesting: LambdaNesting,
    span: Span,
) -> Option<HirExpr> {
    if scan.captures_self || nesting == LambdaNesting::Nested {
        ctx.err(SemanticError::lambda_not_implemented(span));
        return Some(ctx.make_error(span, HirType::Unit));
    }
    if scan.writes_capture {
        ctx.err(SemanticError::closure_capture_written(span));
        return Some(ctx.make_error(span, HirType::Unit));
    }
    for c in &scan.captures {
        // A `Shared<T>` is a refcounted handle: capturing it co-owns the
        // referent (an escaping environment bumps the strong count, a
        // non-escaping one borrows). Balanced downstream, so allowed.
        if matches!(c.ty, HirType::HeapShared(_)) {
            continue;
        }
        if !c.ty.is_by_value_scalar() {
            ctx.err(SemanticError::closure_capture_owning_value(span));
            return Some(ctx.make_error(span, HirType::Unit));
        }
    }
    None
}

/// Rewrite every captured read in a hoisted closure body into an
/// `EnvCapture(i)` leaf. `index_of` maps each captured source to its
/// environment field index; the read's type is preserved (it equals the
/// captured field type). The lambda's own params / locals (id ≥ the marks)
/// are untouched — they resolve against the hoisted frame directly.
pub(super) fn rewrite_body_captures(
    body: &mut HirBlock,
    index_of: &HashMap<CaptureSource, u32>,
    outer: OuterBindings,
) {
    let mut rw = CaptureRewrite { index_of, outer };
    rw.visit_block(body);
}

struct CaptureScan {
    outer: OuterBindings,
    captures: Vec<CaptureInfo>,
    seen: HashSet<CaptureSource>,
    captures_self: bool,
    writes_capture: bool,
}

impl CaptureScan {
    /// Record a first-seen capture of `source` carrying value type `ty`.
    fn record(&mut self, source: CaptureSource, ty: HirType) {
        if self.seen.insert(source) {
            self.captures.push(CaptureInfo { source, ty });
        }
    }
}

impl HirVisit for CaptureScan {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            // A read of an enclosing binding is a capture; the read node's
            // type is the captured value's type (the env field type).
            HirExprKind::Param(id) if self.outer.encloses_param(*id) => {
                self.record(CaptureSource::Param(*id), expr.ty.clone());
            }
            HirExprKind::Local(id) if self.outer.encloses_local(*id) => {
                self.record(CaptureSource::Local(*id), expr.ty.clone());
            }
            HirExprKind::SelfExpr => self.captures_self = true,
            _ => {}
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        // A write whose lvalue is an enclosing binding assigns to a capture —
        // impossible under by-value capture (E0733), so flag it.
        match lvalue {
            HirLValue::Param(id) if self.outer.encloses_param(*id) => self.writes_capture = true,
            HirLValue::Local(id) if self.outer.encloses_local(*id) => self.writes_capture = true,
            _ => {}
        }
        walk_hir_lvalue(self, lvalue);
    }
}

struct CaptureRewrite<'a> {
    index_of: &'a HashMap<CaptureSource, u32>,
    outer: OuterBindings,
}

impl HirVisitMut for CaptureRewrite<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        let replacement = match &expr.kind {
            HirExprKind::Param(id) if self.outer.encloses_param(*id) => {
                self.index_of.get(&CaptureSource::Param(*id)).copied()
            }
            HirExprKind::Local(id) if self.outer.encloses_local(*id) => {
                self.index_of.get(&CaptureSource::Local(*id)).copied()
            }
            _ => None,
        };
        if let Some(i) = replacement {
            // A captured read becomes an env load — a leaf, so no descent.
            expr.kind = HirExprKind::EnvCapture(i);
            return;
        }
        walk_hir_expr_mut(self, expr);
    }
}
