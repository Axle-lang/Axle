//! `EscapeCollector` — read-only `HirVisit` walk that records every
//! `HeapAlloc` `HirNodeId` whose owning value can outlive its
//! declaring scope. The set is consumed by
//! [`super::promoter::StackPromoter`] to decide which allocations
//! stay heap-resident vs. get rewritten to `StackAlloc`.

use super::{
    callee_retains_arg, resolve_call_fid, CalleeOwnershipMap, MethodFidMap, OriginMap,
    OriginVariants,
};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirNodeId, HirStmt, HirStmtKind};
use std::collections::HashSet;

/// Run a read-only escape walk on `block` and return the set of
/// `HirNodeId`s of `HeapAlloc` nodes that escape.
pub(super) fn collect_escaped_block(
    block: &HirBlock,
    callee_ownership: &CalleeOwnershipMap,
    method_fids: &MethodFidMap,
) -> HashSet<HirNodeId> {
    let local_origins = OriginMap::build(block, OriginVariants::HeapOnly);
    let mut collector = EscapeCollector {
        escaped: HashSet::new(),
        callee_ownership,
        method_fids,
        local_origins: &local_origins,
    };
    collector.visit_block(block);
    collector.escaped
}

struct EscapeCollector<'a> {
    escaped: HashSet<HirNodeId>,
    callee_ownership: &'a CalleeOwnershipMap,
    method_fids: &'a MethodFidMap,
    local_origins: &'a OriginMap,
}

impl<'a> EscapeCollector<'a> {
    /// Peel through `Cast` wrappers and mark the underlying node if it
    /// is a `HeapAlloc`. A `Local` read whose binding was initialised
    /// from a `HeapAlloc` (tracked in `local_origins`) marks that
    /// origin too — without this, `let p = new T(); return p;`
    /// would let `StackPromoter` rewrite the `HeapAlloc` even though
    /// its pointer escapes the frame.
    fn mark_if_heap(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::HeapAlloc(_) => {
                self.escaped.insert(expr.id);
            }
            HirExprKind::Cast(c) => self.mark_if_heap(&c.expr),
            HirExprKind::Local(id) => {
                if let Some(origin) = self.local_origins.lookup_local(id.0) {
                    self.escaped.insert(origin);
                }
            }
            HirExprKind::AddrOf(inner) => self.mark_if_heap(inner),
            _ => {}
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
            HirStmtKind::Return(Some(e)) => self.mark_if_heap(e),
            HirStmtKind::Throw(t) => self.mark_if_heap(&t.value),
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
                // Only mark args the callee keeps (an `own` param) —
                // Borrowed / Mutable params can't outlive the call, so a
                // `HeapAlloc` passed there is free to live on the caller's
                // stack. An unknown target (Constructor / Builtin / Vector
                // / Lambda / Import — no `HirParameter` list) conservatively
                // keeps every arg. (Lambda bodies are not walked here;
                // arena promotion is already disabled inside them, so the
                // worst case is a heap alloc that could have been arena —
                // never a use-after-free.)
                let fid = resolve_call_fid(&c.target, self.method_fids);
                for (i, arg) in c.args.iter().enumerate() {
                    if callee_retains_arg(fid, i, self.callee_ownership) {
                        self.mark_if_heap(arg);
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
            // A payload moved into an enum is owned by the enum value and
            // freed by its `DropEnumPayload`. A stack-promoted operand would
            // make that free corrupt the frame, so it must stay heap-resident.
            HirExprKind::EnumCtor { payload, .. } => {
                for arg in payload {
                    self.mark_if_heap(arg);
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
            // Writes through any non-local storage (Field, Index, Deref)
            // can outlive the current frame: the heap value gets attached
            // to a structure / array / pointer the caller may keep. Only
            // direct writes to `Local` / `Param` slots stay scoped, since
            // those are tracked separately via `local_origins`.
            HirExprKind::Assign(a)
                if !matches!(
                    a.target,
                    HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error
                ) =>
            {
                self.mark_if_heap(&a.value);
            }
            HirExprKind::Compound(c)
                if !matches!(
                    c.target,
                    HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error
                ) =>
            {
                self.mark_if_heap(&c.value);
            }
            HirExprKind::ShareOwned(inner) => {
                // `Shared::wrap(own x)` memcpy's the operand into a
                // fresh refcounted slot and then `free`s its original
                // buffer (see `axle_codegen::…::alloc::transitions`).
                // A stack-promoted source would make that `free` corrupt
                // the frame, so the operand must stay heap-resident.
                self.mark_if_heap(inner);
            }
            HirExprKind::Spawn(inner) => {
                // The spawned expression and — when the target is a
                // direct call — each of its arguments escape: the
                // thunk captures them past the current frame.
                self.mark_if_heap(inner);
                if let HirExprKind::Call(call) = &inner.kind {
                    for arg in &call.args {
                        self.mark_if_heap(arg);
                    }
                }
            }
            HirExprKind::Ternary(c) | HirExprKind::If(c) => {
                self.mark_if_heap(&c.then_expr);
                self.mark_if_heap(&c.else_expr);
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}
