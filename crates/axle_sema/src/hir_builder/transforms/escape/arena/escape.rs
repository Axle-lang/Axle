//! Frame-escape collection — the read-only walker that decides which
//! `HirNodeId` allocations end up in `collect_frame_escape`'s set.
//!
//! Allocations in that set must stay on the heap; everything else can
//! be safely promoted to arena by the rewriter in `promote.rs`.

use crate::hir_builder::transforms::escape::{CalleeOwnershipMap, MethodFidMap};
use axle_common::OwnershipKind;
use axle_hir::expr::HirCallTarget;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirNodeId, HirStmt, HirStmtKind};
use std::collections::{HashMap, HashSet};

use super::build_local_origins;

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
    local_origins: &'a HashMap<u32, HirNodeId>,
    callee_ownership: &'a CalleeOwnershipMap,
    method_fids: &'a MethodFidMap,
    /// Stack of currently visited alloc nodes — top is the parent
    /// container for any struct/array/tuple init child.
    alloc_stack: Vec<HirNodeId>,
}

impl<'a> FrameWalker<'a> {
    /// Insert every alloc-id reachable from `expr` (peeling `Cast`,
    /// `AddrOf`, and `Local`→origin) into `set`. Used by both the
    /// "direct frame escape" path and the dependency-edge builders.
    fn collect_alloc_ids(
        set: &mut HashSet<HirNodeId>,
        expr: &HirExpr,
        origins: &HashMap<u32, HirNodeId>,
    ) {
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
                if let Some(origin) = origins.get(&id.0) {
                    set.insert(*origin);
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

    /// `true` when the callee may store arg `i` past return — same
    /// classification used by `super::collector::EscapeCollector`.
    /// Unknown callee or `own`/`shared` param → frame-escape.
    fn callee_keeps(&self, fid: u32, i: usize) -> bool {
        let Some(params) = self.callee_ownership.get(fid as usize) else {
            return true;
        };
        !matches!(
            params.get(i),
            Some(OwnershipKind::Borrowed) | Some(OwnershipKind::Mutable)
        )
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
                    // write lifecycle is tied to that alloc's
                    // escape status (handled by the fixpoint).
                    HirExprKind::Local(id) if self.local_origins.contains_key(&id.0) => {
                        self.add_local_dep(id.0, value);
                    }
                    // Local with no recorded origin (parameter
                    // alias, untracked re-bind, etc.) → can't prove
                    // the receiver is frame-local. Conservative frame
                    // escape, matching the existing BUG-3 guarantee
                    // that `arr[i] = new T()` never silently promotes.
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
            HirStmtKind::Return(Some(e)) | HirStmtKind::Throw(e) => self.mark_frame(e),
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
                let fid = match c.target {
                    HirCallTarget::Function(f) => Some(f.0),
                    HirCallTarget::Method { class, method } => self
                        .method_fids
                        .get(class.0 as usize)
                        .and_then(|m| m.get(method.0 as usize))
                        .copied(),
                    _ => None,
                };
                if let Some(fid) = fid {
                    for (i, arg) in c.args.iter().enumerate() {
                        if self.callee_keeps(fid, i) {
                            self.mark_frame(arg);
                        }
                    }
                } else {
                    // Constructor / Builtin / Lambda / Import — no
                    // ownership metadata. Conservative: every arg may
                    // be stored past return.
                    for a in &c.args {
                        self.mark_frame(a);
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
            HirExprKind::RefcountInc(inner) | HirExprKind::RefcountDec(inner) => {
                // Refcount ops imply shared ownership across frames.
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
    let local_origins = build_local_origins(block);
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
        for (local, origin) in &local_origins {
            if frame.contains(origin) {
                if let Some(children) = w.held_by_local.get(local) {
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
