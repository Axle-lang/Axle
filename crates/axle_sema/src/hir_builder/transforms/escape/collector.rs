//! `EscapeCollector` — read-only `HirVisit` walk that records every
//! `HeapAlloc` `HirNodeId` whose owning value can outlive its
//! declaring scope. The set is consumed by
//! [`super::promoter::StackPromoter`] to decide which allocations
//! stay heap-resident vs. get rewritten to `StackAlloc`.

use super::{CalleeOwnershipMap, MethodFidMap};
use axle_common::OwnershipKind;
use axle_hir::expr::HirCallTarget;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirNodeId, HirStmt, HirStmtKind};
use std::collections::{HashMap, HashSet};

/// Run a read-only escape walk on `block` and return the set of
/// `HirNodeId`s of `HeapAlloc` nodes that escape.
pub(super) fn collect_escaped_block(
    block: &HirBlock,
    callee_ownership: &CalleeOwnershipMap,
    method_fids: &MethodFidMap,
) -> HashSet<HirNodeId> {
    let local_origins = build_local_origins(block);
    let mut collector = EscapeCollector {
        escaped: HashSet::new(),
        callee_ownership,
        method_fids,
        local_origins: &local_origins,
    };
    collector.visit_block(block);
    collector.escaped
}

/// Map every `LocalId.0` whose `let`-init ultimately resolves to a
/// `HeapAlloc` (possibly through `Cast` peels or a chain of
/// re-bindings `let p = q;`) to that `HeapAlloc`'s `HirNodeId`.
/// `EscapeCollector::mark_if_heap` consults this map when it sees
/// a `Local(id)` read in an escape position so the originating
/// `HeapAlloc` is marked even though the read is one indirection
/// removed (`let p = new T(); return p;`).
fn build_local_origins(block: &HirBlock) -> HashMap<u32, HirNodeId> {
    struct Builder {
        origins: HashMap<u32, HirNodeId>,
    }
    impl HirVisit for Builder {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::VariableDecl(v) = &stmt.kind {
                if let Some(init) = &v.init {
                    if let Some(origin) = origin_of_init(init, &self.origins) {
                        self.origins.insert(v.local.0, origin);
                    }
                }
            }
            walk_hir_stmt(self, stmt);
        }
    }
    let mut b = Builder {
        origins: HashMap::new(),
    };
    b.visit_block(block);
    b.origins
}

/// Resolve the `HeapAlloc` origin of an init expression — peeling
/// `Cast` wrappers and following `Local(prev)` re-bindings via the
/// origins map already populated by earlier `let`s in the block.
fn origin_of_init(expr: &HirExpr, origins: &HashMap<u32, HirNodeId>) -> Option<HirNodeId> {
    match &expr.kind {
        HirExprKind::HeapAlloc(_) => Some(expr.id),
        HirExprKind::Cast(c) => origin_of_init(&c.expr, origins),
        HirExprKind::Local(id) => origins.get(&id.0).copied(),
        // Peel projections so `let p = b.field;` / `let p = arr[i];` / `let
        // p = *q;` chase the borrow back to its underlying HeapAlloc origin.
        // Without these arms, escape analysis underestimates: a return-by-
        // value of a heap projection wouldn't mark the parent as escaping
        // and stack promotion would fire on still-live heap data.
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => origin_of_init(&f.receiver, origins),
        HirExprKind::Index(i) => origin_of_init(&i.receiver, origins),
        HirExprKind::Deref(inner) => origin_of_init(inner, origins),
        _ => None,
    }
}

struct EscapeCollector<'a> {
    escaped: HashSet<HirNodeId>,
    callee_ownership: &'a CalleeOwnershipMap,
    method_fids: &'a MethodFidMap,
    local_origins: &'a HashMap<u32, HirNodeId>,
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
                if let Some(origin) = self.local_origins.get(&id.0) {
                    self.escaped.insert(*origin);
                }
            }
            HirExprKind::AddrOf(inner) => self.mark_if_heap(inner),
            _ => {}
        }
    }

    /// A borrowed/mutable parameter cannot outlive the call (the
    /// callee never gets to store it past return), so a `HeapAlloc`
    /// passed in that slot doesn't escape the caller's frame.
    /// Owned/Shared/unspecified stay conservative — the callee may
    /// park them in a long-lived container.
    ///
    /// `None` (unknown callee, out-of-bounds param index) falls
    /// back to the conservative "must escape" path.
    fn callee_keeps_arg(&self, callee_fid: u32, arg_index: usize) -> bool {
        // Unknown callee → must-escape (conservative): metadata-less
        // callee may genuinely store the argument past return.
        let idx = usize::try_from(callee_fid).expect("FunctionId u32 exceeds usize on this target");
        let Some(params) = self.callee_ownership.get(idx) else {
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
                // Only mark args that the callee could plausibly
                // store. Borrowed / Mutable params can't outlive the
                // call, so a `HeapAlloc` passed in those slots is
                // free to live on the caller's stack. Other targets
                // (Constructor, Method, Builtin, …) stay conservative
                // because they have no `HirParameter` list.
                let resolved_fid = match c.target {
                    HirCallTarget::Function(fid) => Some(fid.0),
                    // Methods carry a class+slot pair that resolves
                    // to a top-level FunctionId via the dispatch
                    // table. Looking it up here lets the per-arg
                    // ownership refinement apply uniformly to
                    // method calls.
                    HirCallTarget::Method { class, method } => {
                        let ci = usize::try_from(class.0)
                            .expect("TypeId u32 exceeds usize on this target");
                        let mi = usize::try_from(method.0)
                            .expect("MethodId u32 exceeds usize on this target");
                        self.method_fids.get(ci).and_then(|m| m.get(mi)).copied()
                    }
                    // `Lambda(_)` arm: the lambda's body expressions
                    // are NOT walked here; capture-escape analysis is
                    // deferred until lambda lowering exists end-to-end.
                    // `super::arena::mod` already disables arena
                    // promotion inside lambda bodies for the same reason,
                    // so the worst case today is a heap allocation that
                    // could have been an arena one — never a use-after-free.
                    HirCallTarget::Constructor(_)
                    | HirCallTarget::Builtin(_)
                    | HirCallTarget::Lambda(_)
                    | HirCallTarget::Import(_) => None,
                };
                if let Some(fid) = resolved_fid {
                    for (i, arg) in c.args.iter().enumerate() {
                        if self.callee_keeps_arg(fid, i) {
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
