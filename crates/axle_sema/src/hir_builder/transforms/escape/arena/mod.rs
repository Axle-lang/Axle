//! Arena promotion — second-pass HIR rewrite that runs **after**
//! [`crate::hir_builder::transforms::escape::promoter::StackPromoter`].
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
//!   as `StackPromoter`: the LLVM value is an `i64` registry handle,
//!   not a struct on the heap.
//! - **Conditional / If expression branches escape conservatively**
//!   to frame. Tracking the result-of-conditional flow is a
//!   follow-up.
//! - **Lambda capture is opaque** — any value visible in a lambda's
//!   body is treated as if it escaped past the enclosing function.
//!   This pass does not yet model the cross-frame closure path; the
//!   default is to leave such allocs on the heap.
//!
//! ## Layout
//!
//! - `mod.rs` — entry `promote_arena_allocations` + shared helpers
//!   (`build_local_origins`, `origin_of`, `collect_destructor_classes`).
//! - `escape.rs` — `FrameWalker` + `collect_frame_escape`.
//! - `promote.rs` — `ArenaPromoter` HirVisitMut.

mod escape;
mod promote;

use super::{CalleeOwnershipMap, MethodFidMap};
use axle_hir::visitor::{walk_hir_stmt, HirVisit, HirVisitMut};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirFunctionKind, HirNodeId, HirProgram, HirStmt, HirStmtKind,
    TypeId,
};
use std::collections::{HashMap, HashSet};

use escape::collect_frame_escape;
use promote::ArenaPromoter;

/// Promote every scope-only-escaped `HeapAlloc` to `ArenaAlloc`.
/// Must run **after** `super::promote_stack_allocations` — the
/// stack pass clears the trivially-non-escaping case first, leaving
/// only allocs that escape SOMEWHERE for this pass to classify.
pub(super) fn promote_arena_allocations(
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
    // Lambdas are intentionally skipped: they execute in a captured-
    // environment frame, and arena promotion inside their bodies is
    // gated on the closure / capture analysis (see roadmap). Touching
    // `lambdas` here would be a no-op — the loop is omitted entirely.
    let _ = lambdas;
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

/// Map every `LocalId.0` whose `let`-init resolves to an alloc node
/// to that alloc's `HirNodeId`. Used by the frame-escape walker to
/// link writes through a local-receiver back to the alloc the local
/// originally held.
pub(super) fn build_local_origins(block: &HirBlock) -> HashMap<u32, HirNodeId> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::OwnershipKind;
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
