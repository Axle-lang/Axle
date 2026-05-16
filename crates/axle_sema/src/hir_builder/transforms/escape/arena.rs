//! Arena promotion — second-pass HIR rewrite that runs **after**
//! [`super::promoter::StackPromoter`].
//!
//! ## What it does
//!
//! For every `HirExprKind::HeapAlloc` left over by the stack pass
//! (i.e. the alloc was flagged as escaping its declaring scope),
//! classify the escape as either
//!
//! - **frame escape** — the value crosses the function boundary
//!   (return, throw, spawn, stored through a `Deref` / `Param`
//!   lvalue, passed to a callee that takes ownership)
//! - **scope escape only** — the value outlives a lexical block
//!   but is confined to the current frame (held by a non-escaping
//!   local container, stored in a struct field of an outer alloc
//!   that itself does not frame-escape, …)
//!
//! Scope-only allocations are rewritten to `HirExprKind::ArenaAlloc`
//! so codegen emits `axle_arena_allocate` instead of `malloc`. The
//! per-function `axle_arena_reset` at exit reclaims their storage in
//! O(chunks) without any individual `free`.
//!
//! ## Safety rails
//!
//! - **Classes with a user destructor are never promoted.** Arena
//!   reset is a bulk free; per-object dtors do not run. Tracked via
//!   the `Destructor` variant of `HirFunctionKind`.
//! - **Stdlib handle classes are never promoted.** Same reasoning
//!   as [`super::promoter::StackPromoter`]: the LLVM value is an
//!   `i64` registry handle, not a struct on the heap.
//! - **Conditional / If expression branches escape conservatively**
//!   to frame. Tracking the result-of-conditional flow is a
//!   follow-up.
//! - **Lambda capture is opaque** — any value visible in a lambda's
//!   body is treated as if it escaped past the enclosing function.
//!   This pass does not yet model the cross-frame closure path; the
//!   default is to leave such allocs on the heap.

use super::{CalleeOwnershipMap, MethodFidMap};
use axle_common::OwnershipKind;
use axle_hir::expr::HirCallTarget;
use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_expr_mut, walk_hir_stmt, HirVisit, HirVisitMut,
};
use axle_hir::{
    ArenaId, HirAllocation, HirArenaAllocation, HirBlock, HirExpr, HirExprKind, HirFunctionKind,
    HirLValue, HirNodeId, HirProgram, HirStmt, HirStmtKind, TypeId,
};
use std::collections::{HashMap, HashSet};

// ─── Public entry ──────────────────────────────────────────────────────

/// Promote every scope-only-escaped `HeapAlloc` to `ArenaAlloc`.
/// Must run **after** [`super::promote_stack_allocations`] — the
/// stack pass clears the trivially-non-escaping case first, leaving
/// only allocs that escape SOMEWHERE for this pass to classify.
pub fn promote_arena_allocations(
    program: &mut HirProgram,
    callee_ownership: &CalleeOwnershipMap,
    method_fids: &MethodFidMap,
) {
    let classes_with_dtor = collect_destructor_classes(program);
    let HirProgram {
        functions,
        lambdas,
        stdlib_handle_classes,
        ..
    } = program;

    for f in functions.iter_mut() {
        // Skip async / native — async bodies are state-machine-lowered
        // later and their alloc lifetimes don't follow the synchronous
        // function-exit reset model; native fns have no body.
        if f.is_async || f.is_native {
            continue;
        }
        let frame = collect_frame_escape(&f.body, callee_ownership, method_fids);
        ArenaPromoter::new(frame, &classes_with_dtor, stdlib_handle_classes)
            .visit_block(&mut f.body);
    }
    for lam in lambdas.iter_mut() {
        // Lambdas execute in a captured-environment frame; conservatively
        // disable arena promotion inside their bodies for now — the
        // closure / capture analysis hasn't been integrated.
        let _ = lam;
    }
}

/// Set of class `TypeId`s declaring a user destructor — those classes
/// must never be arena-promoted because `axle_arena_reset` skips
/// per-object dtors.
fn collect_destructor_classes(program: &HirProgram) -> HashSet<TypeId> {
    let mut s = HashSet::new();
    for f in &program.functions {
        if let HirFunctionKind::Destructor { class, .. } = f.kind {
            s.insert(class);
        }
    }
    s
}

// ─── Frame-escape collector ────────────────────────────────────────────

/// Map every `LocalId.0` whose `let`-init resolves to an alloc node
/// to that alloc's `HirNodeId`. Used by the frame-escape walker to
/// link writes through a local-receiver back to the alloc the local
/// originally held.
fn build_local_origins(block: &HirBlock) -> HashMap<u32, HirNodeId> {
    struct B {
        origins: HashMap<u32, HirNodeId>,
    }
    impl HirVisit for B {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::VariableDecl(v) = &stmt.kind {
                if let Some(init) = &v.init {
                    if let Some(origin) = origin_of(init, &self.origins) {
                        self.origins.insert(v.local.0, origin);
                    }
                }
            }
            walk_hir_stmt(self, stmt);
        }
    }
    let mut b = B {
        origins: HashMap::new(),
    };
    b.visit_block(block);
    b.origins
}

/// Peel `Cast` and follow re-binds (`let p = q;`) back to the alloc
/// `HirNodeId` that ultimately materialised the value, if any.
/// Accepts `HeapAlloc` / `StackAlloc` / `ArenaAlloc` / `SharedAlloc`
/// because the local origins are built after the stack pass.
fn origin_of(expr: &HirExpr, origins: &HashMap<u32, HirNodeId>) -> Option<HirNodeId> {
    match &expr.kind {
        HirExprKind::HeapAlloc(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::SharedAlloc(_) => Some(expr.id),
        HirExprKind::Cast(c) => origin_of(&c.expr, origins),
        HirExprKind::Local(id) => origins.get(&id.0).copied(),
        _ => None,
    }
}

struct FrameWalker<'a> {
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
    /// classification used by [`super::collector::EscapeCollector`].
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

impl<'a> FrameWalker<'a> {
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

/// Collect the set of `HirNodeId`s for allocs that escape the
/// **function**. Allocs whose only escape positions are scope-local
/// (held by a non-frame-escaping container) end up outside the set,
/// making them eligible for arena promotion.
fn collect_frame_escape(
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

// ─── Promoter ──────────────────────────────────────────────────────────

struct ArenaPromoter<'h> {
    frame_escaped: HashSet<HirNodeId>,
    classes_with_dtor: &'h HashSet<TypeId>,
    stdlib_handle_classes: &'h HashSet<TypeId>,
}

impl<'h> ArenaPromoter<'h> {
    fn new(
        frame_escaped: HashSet<HirNodeId>,
        classes_with_dtor: &'h HashSet<TypeId>,
        stdlib_handle_classes: &'h HashSet<TypeId>,
    ) -> Self {
        Self {
            frame_escaped,
            classes_with_dtor,
            stdlib_handle_classes,
        }
    }
}

impl<'h> HirVisitMut for ArenaPromoter<'h> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Walk children first so nested allocs are promoted too.
        walk_hir_expr_mut(self, expr);

        let alloc_ty = match &expr.kind {
            HirExprKind::HeapAlloc(a) => Some(a.ty),
            _ => None,
        };
        let Some(ty) = alloc_ty else { return };

        // Three reasons to leave the alloc on the heap:
        //   1. It frame-escapes — caller may read after the reset.
        //   2. Stdlib handle class — value is an i64 registry handle,
        //      not a real struct.
        //   3. Class has a user destructor — arena reset would skip it.
        if self.frame_escaped.contains(&expr.id) {
            return;
        }
        if self.stdlib_handle_classes.contains(&ty) {
            return;
        }
        if self.classes_with_dtor.contains(&ty) {
            return;
        }

        let old = std::mem::replace(&mut expr.kind, HirExprKind::Error);
        if let HirExprKind::HeapAlloc(HirAllocation { ty, args }) = old {
            expr.kind = HirExprKind::ArenaAlloc(HirArenaAllocation {
                ty,
                args,
                // Single per-function arena today — codegen ignores
                // the `arena` field, matches the existing
                // `arena_allocate` lowering at allocation.rs:113.
                arena: ArenaId::new(0),
            });
            // Type annotation stays as the original `HeapOwned<T>`
            // — codegen dispatches on `kind`, not `ty`, mirroring
            // the StackPromoter contract.
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirAllocation, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId,
        HirProgram, HirStmt, HirStmtKind, HirType, TypeId,
    };

    fn sp() -> Span {
        Span::dummy()
    }

    fn heap_node(id: u32, ty: TypeId) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            sp(),
            HirType::HeapOwned(Box::new(HirType::User(ty))),
            HirExprKind::HeapAlloc(HirAllocation { ty, args: vec![] }),
        )
    }

    fn make_program(body: HirBlock) -> HirProgram {
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::Unit,
            body,
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: sp(),
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: axle_hir::InlineHint::None,
        });
        prog
    }

    fn callee_ownership(prog: &HirProgram) -> CalleeOwnershipMap {
        prog.functions
            .iter()
            .map(|f| f.params.iter().map(|p| p.ownership).collect())
            .collect()
    }

    fn method_fids(prog: &HirProgram) -> MethodFidMap {
        prog.types
            .iter()
            .map(|(_, def)| match def {
                axle_hir::HirTypeDef::Class { methods, .. } => {
                    methods.iter().map(|fid| fid.0).collect()
                }
                _ => Vec::new(),
            })
            .collect()
    }

    /// Returned alloc must remain `HeapAlloc` — it crosses the
    /// function boundary so the arena reset would dangle the caller.
    #[test]
    fn returned_alloc_stays_heap() {
        let ty = TypeId::new(0);
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(heap_node(1, ty))),
                sp(),
            )],
            sp(),
        );
        let mut prog = make_program(body);
        let co = callee_ownership(&prog);
        let mf = method_fids(&prog);
        promote_arena_allocations(&mut prog, &co, &mf);
        let HirStmtKind::Return(Some(e)) = &prog.functions[0].body.stmts[0].kind else {
            panic!();
        };
        assert!(
            matches!(e.kind, HirExprKind::HeapAlloc(_)),
            "returned alloc must stay HeapAlloc; got {:?}",
            e.kind
        );
    }

    /// An expression-statement HeapAlloc that does not appear in any
    /// frame-escape position is arena-promotable: nothing references
    /// it past the function exit.
    #[test]
    fn standalone_alloc_promotes_to_arena() {
        let ty = TypeId::new(0);
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(heap_node(1, ty)),
                sp(),
            )],
            sp(),
        );
        let mut prog = make_program(body);
        let co = callee_ownership(&prog);
        let mf = method_fids(&prog);
        promote_arena_allocations(&mut prog, &co, &mf);
        let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
            panic!();
        };
        assert!(
            matches!(e.kind, HirExprKind::ArenaAlloc(_)),
            "scope-local alloc must promote to ArenaAlloc; got {:?}",
            e.kind
        );
    }

    /// Class with a user destructor must NOT be arena-promoted — the
    /// reset would silently skip the dtor.
    #[test]
    fn class_with_destructor_stays_heap() {
        use axle_hir::{HirParameter, ParamId};
        let ty = TypeId::new(0);
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(heap_node(1, ty)),
                sp(),
            )],
            sp(),
        );
        let mut prog = make_program(body);
        // Register a destructor for the class.
        prog.push_function(HirFunction {
            kind: axle_hir::HirFunctionKind::Destructor {
                class: ty,
                self_param: ParamId::new(0),
            },
            id: FunctionId::new(1),
            name: "Foo::__dtor".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "self".into(),
                ty: HirType::HeapOwned(Box::new(HirType::User(ty))),
                ownership: OwnershipKind::Owned,
                noalias: false,
                span: sp(),
                slot_class: axle_hir::SlotClass::default(),
                abi_attrs: axle_hir::ParamAbiAttrs::default(),
            }],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![], sp()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: sp(),
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: axle_hir::InlineHint::None,
        });
        let co = callee_ownership(&prog);
        let mf = method_fids(&prog);
        promote_arena_allocations(&mut prog, &co, &mf);
        let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
            panic!();
        };
        assert!(
            matches!(e.kind, HirExprKind::HeapAlloc(_)),
            "alloc of class with dtor must stay HeapAlloc; got {:?}",
            e.kind
        );
    }
}
