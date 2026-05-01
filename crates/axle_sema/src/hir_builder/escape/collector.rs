//! `EscapeCollector` — read-only `HirVisit` walk that records every
//! `HeapAlloc` `HirNodeId` whose owning value can outlive its
//! declaring scope. The set is consumed by
//! [`super::promoter::StackPromoter`] to decide which allocations
//! stay heap-resident vs. get rewritten to `StackAlloc`.

use super::CalleeOwnershipMap;
use axle_common::OwnershipKind;
use axle_hir::expr::HirCallTarget;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirNodeId, HirStmt, HirStmtKind};
use std::collections::HashSet;

/// Run a read-only escape walk on `block` and return the set of
/// `HirNodeId`s of `HeapAlloc` nodes that escape.
pub(super) fn collect_escaped_block(
    block: &HirBlock,
    callee_ownership: &CalleeOwnershipMap,
) -> HashSet<HirNodeId> {
    let mut collector = EscapeCollector {
        escaped: HashSet::new(),
        callee_ownership,
    };
    collector.visit_block(block);
    collector.escaped
}

struct EscapeCollector<'a> {
    escaped: HashSet<HirNodeId>,
    callee_ownership: &'a CalleeOwnershipMap,
}

impl<'a> EscapeCollector<'a> {
    /// Peel through `Cast` wrappers and mark the underlying node if it
    /// is a `HeapAlloc`.
    fn mark_if_heap(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::HeapAlloc(_) => {
                self.escaped.insert(expr.id);
            }
            HirExprKind::Cast(c) => self.mark_if_heap(&c.expr),
            _ => {}
        }
    }

    /// Audit P5 Tâche E: a borrowed/mutable parameter cannot
    /// outlive the call (the callee never gets to store it past
    /// return), so a `HeapAlloc` passed in that slot doesn't
    /// escape the caller's frame. Owned/Shared/unspecified stay
    /// conservative — the callee may park them in a long-lived
    /// container.
    ///
    /// `None` (unknown callee, out-of-bounds param index) falls
    /// back to the conservative "must escape" path.
    fn callee_keeps_arg(&self, callee_fid: u32, arg_index: usize) -> bool {
        // Unknown callee → must-escape (conservative). The earlier
        // `return false` here was the inverse: it claimed "ne garde
        // pas" on missing metadata and let `StackPromoter` promote a
        // `HeapAlloc` whose argument might genuinely outlive the
        // caller's frame. Aligning the unknown-callee path with the
        // documented "must escape" fallback fixes that.
        let Some(params) = self.callee_ownership.get(callee_fid as usize) else {
            return true;
        };
        match params.get(arg_index) {
            Some(OwnershipKind::Borrowed) | Some(OwnershipKind::Mutable) => false,
            Some(OwnershipKind::Owned) | Some(OwnershipKind::Shared) | None => true,
        }
    }
}

impl<'a> HirVisit for EscapeCollector<'a> {
    fn visit_block(&mut self, block: &HirBlock) {
        // The block's tail expression acts like a return value — an
        // escape point for whatever `HeapAlloc` materialises there.
        if let Some(result) = &block.result {
            self.mark_if_heap(result);
        }
        walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::Return(Some(e)) | HirStmtKind::Throw(e) => self.mark_if_heap(e),
            HirStmtKind::SuperCall(sc) => {
                for a in &sc.args {
                    self.mark_if_heap(a);
                }
            }
            HirStmtKind::TryResources(tr) => {
                for r in &tr.resources {
                    // Ownership transferred to the try-with-resources machinery.
                    self.mark_if_heap(&r.init);
                }
            }
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Call(c) => {
                // Audit P5 Tâche E: only mark args that the callee
                // could plausibly store. Borrowed / Mutable params
                // can't outlive the call, so a `HeapAlloc` passed
                // in those slots is free to live on the caller's
                // stack. Other targets (Constructor, Method,
                // Builtin, …) keep the legacy conservative path
                // because they have no `HirParameter` list.
                if let HirCallTarget::Function(fid) = c.target {
                    for (i, arg) in c.args.iter().enumerate() {
                        if self.callee_keeps_arg(fid.0, i) {
                            self.mark_if_heap(arg);
                        }
                    }
                } else {
                    for a in &c.args {
                        self.mark_if_heap(a);
                    }
                }
            }
            HirExprKind::HeapAlloc(a)
            | HirExprKind::StackAlloc(a)
            | HirExprKind::SharedAlloc(a) => {
                for arg in &a.args {
                    self.mark_if_heap(arg);
                }
            }
            HirExprKind::ArenaAlloc(a) => {
                for arg in &a.args {
                    self.mark_if_heap(arg);
                }
            }
            HirExprKind::StructInit(s) => {
                for f in &s.fields {
                    self.mark_if_heap(&f.value);
                }
            }
            HirExprKind::ArrayInit(xs) | HirExprKind::TupleInit(xs) => {
                for x in xs {
                    self.mark_if_heap(x);
                }
            }
            HirExprKind::ArrayRepeat { value, .. } => {
                self.mark_if_heap(value);
            }
            HirExprKind::Assign(a) if matches!(a.target, HirLValue::Field { .. }) => {
                self.mark_if_heap(&a.value);
            }
            HirExprKind::Compound(c) if matches!(c.target, HirLValue::Field { .. }) => {
                self.mark_if_heap(&c.value);
            }
            HirExprKind::Spawn(inner) => self.mark_if_heap(inner),
            HirExprKind::Ternary(c) | HirExprKind::If(c) => {
                self.mark_if_heap(&c.then_expr);
                self.mark_if_heap(&c.else_expr);
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}
