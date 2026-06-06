//! Frame-escape collection — the read-only walker that decides which
//! `HirNodeId` allocations end up in `collect_frame_escape`'s set.
//!
//! Allocations in that set must stay on the heap; everything else can
//! be safely promoted to arena by the rewriter in `promote.rs`.

use crate::hir_passes::escape::{
    callee_retains_arg, resolve_call_fid, CalleeOwnershipMap, MethodFidMap, OriginMap,
    OriginVariants,
};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirLValue, HirNodeId, HirStmt, HirStmtKind, HirType,
};
use std::collections::{HashMap, HashSet};

/// `true` for a `HeapOwned<class>` object value — a single owned heap
/// instance whose container field releases it with `libc::free`
/// (audit L-3). Excludes `HeapOwned<primitive>` array buffers (no class
/// id) and `HeapShared` / arena / borrow wrappers.
fn is_heap_owned_object(ty: &HirType) -> bool {
    matches!(ty, HirType::HeapOwned(inner) if inner.peel_class_id().is_some())
}

pub(super) struct FrameWalker<'a> {
    /// Allocs that directly appear in a frame-escape position.
    direct: HashSet<HirNodeId>,
    /// `parent_alloc → [child_alloc]` — child stored inside parent's
    /// constructor args / struct field / array element. If parent
    /// frame-escapes, so does child (fixpoint propagation).
    held_by_alloc: HashMap<HirNodeId, Vec<HirNodeId>>,
    /// `local_id → [child_alloc]` — child stored into local's field
    /// / indexed slot. If the local's origin alloc frame-escapes,
    /// so does child.
    held_by_local: HashMap<u32, Vec<HirNodeId>>,
    local_origins: &'a OriginMap,
    callee_ownership: &'a CalleeOwnershipMap,
    method_fids: &'a MethodFidMap,
    /// Stack of currently visited alloc nodes — top is the parent
    /// container for any struct/array/tuple init child.
    alloc_stack: Vec<HirNodeId>,
}

impl<'a> FrameWalker<'a> {
    /// Insert every alloc-id reachable from `expr` into `set`,
    /// peeling `Cast` / `AddrOf` / `Local` → origin. Used by both
    /// the "direct frame escape" path and the dependency-edge
    /// builders.
    fn collect_alloc_ids(set: &mut HashSet<HirNodeId>, expr: &HirExpr, origins: &OriginMap) {
        match &expr.kind {
            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::SharedAlloc(_) => {
                set.insert(expr.id);
            }
            HirExprKind::Cast(c) => Self::collect_alloc_ids(set, &c.expr, origins),
            HirExprKind::AddrOf(inner) => Self::collect_alloc_ids(set, inner, origins),
            HirExprKind::Local(id) => {
                if let Some(origin) = origins.lookup_local(id.0) {
                    set.insert(origin);
                }
            }
            _ => {}
        }
    }

    fn mark_frame(&mut self, expr: &HirExpr) {
        Self::collect_alloc_ids(&mut self.direct, expr, self.local_origins);
    }

    fn add_alloc_dep(&mut self, parent: HirNodeId, child: &HirExpr) {
        let mut tmp = HashSet::new();
        Self::collect_alloc_ids(&mut tmp, child, self.local_origins);
        let entry = self.held_by_alloc.entry(parent).or_default();
        for id in tmp {
            entry.push(id);
        }
    }

    fn add_local_dep(&mut self, local: u32, child: &HirExpr) {
        let mut tmp = HashSet::new();
        Self::collect_alloc_ids(&mut tmp, child, self.local_origins);
        let entry = self.held_by_local.entry(local).or_default();
        for id in tmp {
            entry.push(id);
        }
    }

    fn handle_assign(&mut self, target: &HirLValue, value: &HirExpr) {
        match target {
            HirLValue::Local(_) | HirLValue::Error => {
                // Pure rebind; tracked via `local_origins`.
            }
            HirLValue::Param(_) | HirLValue::Deref(_) => {
                // Param storage outlives the frame; Deref might point
                // at a global / heap region the caller can read.
                self.mark_frame(value);
            }
            HirLValue::Field { receiver, .. } | HirLValue::Index { receiver, .. } => {
                match &receiver.kind {
                    // Local-receiver with a known origin alloc: the
                    // write lifecycle is tied to that alloc's escape
                    // status (handled by the fixpoint) — EXCEPT a
                    // `HeapOwned<class>` object stored into a field is
                    // reclaimed by the container's synthesised destructor
                    // via `libc::free` (audit L-3). An arena pointer
                    // can't be individually freed, so such a value must
                    // stay heap-resident: force a frame escape for it
                    // instead of tying it to the (possibly arena/stack)
                    // container's lifetime.
                    HirExprKind::Local(id) if self.local_origins.contains_local(id.0) => {
                        if is_heap_owned_object(&value.ty) {
                            self.mark_frame(value);
                        } else {
                            self.add_local_dep(id.0, value);
                        }
                    }
                    // Local with no recorded origin (parameter
                    // alias, untracked re-bind, etc.) → cannot prove
                    // the receiver is frame-local. Conservative frame
                    // escape so `arr[i] = new T()` never silently
                    // promotes a still-reachable allocation.
                    HirExprKind::Local(_) | HirExprKind::Param(_) | HirExprKind::Deref(_) => {
                        self.mark_frame(value)
                    }
                    _ => self.mark_frame(value),
                }
            }
        }
    }
}

impl<'a> HirVisit for FrameWalker<'a> {
    fn visit_block(&mut self, block: &HirBlock) {
        // Block-tail-as-expression is a frame escape only when the
        // block IS the function body — but `visit_block` is called
        // for every nested block too. Conservative: mark frame.
        // (Refinement would require threading a "is_fn_body_tail"
        // bit through the visitor.)
        if let Some(tail) = &block.result {
            self.mark_frame(tail);
        }
        walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::Return(Some(e)) => self.mark_frame(e),
            HirStmtKind::Throw(t) => self.mark_frame(&t.value),
            HirStmtKind::SuperCall(sc) => {
                for a in &sc.args {
                    self.mark_frame(a);
                }
            }
            HirStmtKind::TryResources(tr) => {
                for r in &tr.resources {
                    self.mark_frame(&r.init);
                }
            }
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Call(c) => {
                // Frame-escape only the args the callee keeps (an `own`
                // param). An unknown target (Constructor / Builtin / Lambda
                // / Import — no ownership metadata) conservatively keeps
                // every arg. Resolution shared with the stack-escape pass.
                let fid = resolve_call_fid(&c.target, self.method_fids);
                for (i, arg) in c.args.iter().enumerate() {
                    if callee_retains_arg(fid, i, self.callee_ownership) {
                        self.mark_frame(arg);
                    }
                }
                walk_hir_expr(self, expr);
                return;
            }
            HirExprKind::HeapAlloc(a)
            | HirExprKind::StackAlloc(a)
            | HirExprKind::SharedAlloc(a) => {
                self.alloc_stack.push(expr.id);
                for arg in &a.args {
                    self.add_alloc_dep(expr.id, arg);
                }
                walk_hir_expr(self, expr);
                self.alloc_stack.pop();
                return;
            }
            HirExprKind::ArenaAlloc(a) => {
                self.alloc_stack.push(expr.id);
                for arg in &a.args {
                    self.add_alloc_dep(expr.id, arg);
                }
                walk_hir_expr(self, expr);
                self.alloc_stack.pop();
                return;
            }
            HirExprKind::StructInit(s) => {
                if let Some(&parent) = self.alloc_stack.last() {
                    for f in &s.fields {
                        self.add_alloc_dep(parent, &f.value);
                    }
                } else {
                    for f in &s.fields {
                        self.mark_frame(&f.value);
                    }
                }
            }
            HirExprKind::ArrayInit(xs) | HirExprKind::TupleInit(xs) => {
                if let Some(&parent) = self.alloc_stack.last() {
                    for x in xs {
                        self.add_alloc_dep(parent, x);
                    }
                } else {
                    for x in xs {
                        self.mark_frame(x);
                    }
                }
            }
            HirExprKind::ArrayRepeat { value, .. } => {
                if let Some(&parent) = self.alloc_stack.last() {
                    self.add_alloc_dep(parent, value);
                } else {
                    self.mark_frame(value);
                }
            }
            HirExprKind::Assign(a) => self.handle_assign(&a.target, &a.value),
            HirExprKind::Compound(c) => self.handle_assign(&c.target, &c.value),
            HirExprKind::Spawn(inner) => self.mark_frame(inner),
            HirExprKind::Ternary(c) | HirExprKind::If(c) => {
                // Conservative: the conditional's value might flow
                // anywhere the parent context expects. Mark as frame.
                self.mark_frame(&c.then_expr);
                self.mark_frame(&c.else_expr);
            }
            HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } => {
                // Refcount ops imply shared ownership across frames.
                self.mark_frame(inner);
            }
            HirExprKind::ShareOwned(inner) => {
                // `Shared::wrap(own x)` frees the operand's buffer with
                // libc `free` (see `axle_codegen::…::alloc::transitions`).
                // An arena pointer cannot be individually freed, so the
                // operand must stay a real heap allocation.
                self.mark_frame(inner);
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// Collect the set of `HirNodeId`s for allocs that escape the
/// **function**. Allocs whose only escape positions are scope-local
/// (held by a non-frame-escaping container) end up outside the set,
/// making them eligible for arena promotion.
pub(super) fn collect_frame_escape(
    block: &HirBlock,
    callee_ownership: &CalleeOwnershipMap,
    method_fids: &MethodFidMap,
) -> HashSet<HirNodeId> {
    let local_origins = OriginMap::build(block, OriginVariants::AllFour);
    let mut w = FrameWalker {
        direct: HashSet::new(),
        held_by_alloc: HashMap::new(),
        held_by_local: HashMap::new(),
        local_origins: &local_origins,
        callee_ownership,
        method_fids,
        alloc_stack: Vec::new(),
    };
    w.visit_block(block);

    // Fixpoint: propagate frame-escape through container edges.
    let mut frame = w.direct;
    loop {
        let before = frame.len();
        // Snapshot to avoid mutable-borrow-while-iterating.
        let snapshot: Vec<HirNodeId> = frame.iter().copied().collect();
        for parent in snapshot {
            if let Some(children) = w.held_by_alloc.get(&parent) {
                for &c in children {
                    frame.insert(c);
                }
            }
        }
        for (local, origin) in local_origins.iter_locals() {
            if frame.contains(&origin) {
                if let Some(children) = w.held_by_local.get(&local) {
                    for &c in children {
                        frame.insert(c);
                    }
                }
            }
        }
        if frame.len() == before {
            break;
        }
    }
    frame
}
