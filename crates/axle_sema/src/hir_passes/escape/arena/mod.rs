//! Arena promotion — second-pass HIR rewrite that runs **after**
//! [`crate::hir_passes::escape::promoter::StackPromoter`].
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
//!   to frame; the result-of-conditional flow is not tracked.
//! - **Lambda capture is opaque** — any value visible in a lambda's
//!   body is treated as if it escaped past the enclosing function.
//!   The cross-frame closure path is not modelled, so such allocs
//!   stay on the heap.
//!
//! ## Layout
//!
//! - `mod.rs` — entry `promote_arena_allocations` + destructor-class
//!   lookup. The local-origin map comes from the shared
//!   [`super::OriginMap`] so the stack and arena passes see the
//!   same alias graph.
//! - `escape.rs` — `FrameWalker` + `collect_frame_escape`.
//! - `promote.rs` — `ArenaPromoter` HirVisitMut.

mod escape;
mod promote;

use super::{CalleeAsyncMap, CalleeOwnershipMap, MethodFidMap};
use axle_hir::visitor::HirVisitMut;
use axle_hir::{HirFunctionKind, HirProgram, TypeId};
use std::collections::HashSet;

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
    callee_async: &CalleeAsyncMap,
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
        let frame = collect_frame_escape(&f.body, callee_ownership, method_fids, callee_async);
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
            HirExprKind::HeapAlloc(HirAllocation {
                ty,
                args: vec![],
                strategy: axle_hir::HirAllocStrategy::default(),
            }),
        )
    }

    fn make_program(body: HirBlock) -> HirProgram {
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            body,
            span: sp(),
            ..Default::default()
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

    fn async_table(prog: &HirProgram) -> CalleeAsyncMap {
        prog.functions.iter().map(|f| f.is_async).collect()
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
        let at = async_table(&prog);
        promote_arena_allocations(&mut prog, &co, &mf, &at);
        let HirStmtKind::Return(Some(e)) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("test fixture inserted a Return(Some(_)) above");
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
        let at = async_table(&prog);
        promote_arena_allocations(&mut prog, &co, &mf, &at);
        let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("test fixture inserted an Expression statement above");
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
                span: sp(),
                ..Default::default()
            }],
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        });
        let co = callee_ownership(&prog);
        let mf = method_fids(&prog);
        let at = async_table(&prog);
        promote_arena_allocations(&mut prog, &co, &mf, &at);
        let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("test fixture inserted an Expression statement above");
        };
        assert!(
            matches!(e.kind, HirExprKind::HeapAlloc(_)),
            "alloc of class with dtor must stay HeapAlloc; got {:?}",
            e.kind
        );
    }

    /// F2 — an `EnumCtor` whose payload is a heap object, returned from
    /// the function, must keep its payload `HeapAlloc`. The enum stores
    /// the payload by pointer and is freed by its synthesised teardown
    /// (never by an arena reset); an arena-promoted payload would dangle
    /// in the caller after the per-frame arena resets at function exit.
    #[test]
    fn returned_enum_ctor_object_payload_stays_heap() {
        let ty = TypeId::new(0);
        let payload = heap_node(1, ty);
        let enum_ctor = HirExpr::new(
            HirNodeId::new(2),
            sp(),
            HirType::User(ty),
            HirExprKind::EnumCtor {
                enum_ty: ty,
                variant_index: 0,
                discriminant: 0,
                payload: vec![payload],
            },
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(enum_ctor)), sp())],
            sp(),
        );
        let mut prog = make_program(body);
        let co = callee_ownership(&prog);
        let mf = method_fids(&prog);
        let at = async_table(&prog);
        promote_arena_allocations(&mut prog, &co, &mf, &at);
        let HirStmtKind::Return(Some(e)) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("test fixture inserted a Return(Some(_)) above");
        };
        let HirExprKind::EnumCtor { payload, .. } = &e.kind else {
            unreachable!("test fixture inserted an EnumCtor above");
        };
        assert!(
            matches!(payload[0].kind, HirExprKind::HeapAlloc(_)),
            "returned enum payload must stay HeapAlloc; got {:?}",
            payload[0].kind
        );
    }

    /// F1 (arena side) — a heap object passed to an `async` callee whose
    /// parameter is `Borrowed` must NOT be arena-promoted: the argument
    /// is moved into the persistent coroutine frame, so an arena pointer
    /// would dangle once the caller frame's arena resets.
    #[test]
    fn arg_to_async_borrowed_param_stays_heap() {
        use axle_hir::expr::{HirCallExpr, HirCallTarget};
        use axle_hir::{HirParameter, ParamId};
        // OwnershipKind is already imported at the test-module top.
        let ty = TypeId::new(0);
        // Callee fid 1 is async with one Borrowed object parameter.
        let arg = heap_node(1, ty);
        let call = HirExpr::new(
            HirNodeId::new(2),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: vec![arg],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
            sp(),
        );
        let mut prog = make_program(body);
        prog.push_function(HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(1),
            name: "fetch".into(),
            is_async: true,
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "p".into(),
                ty: HirType::HeapOwned(Box::new(HirType::User(ty))),
                ownership: OwnershipKind::Borrowed,
                span: sp(),
                ..Default::default()
            }],
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        });
        let co = callee_ownership(&prog);
        let mf = method_fids(&prog);
        let at = async_table(&prog);
        promote_arena_allocations(&mut prog, &co, &mf, &at);
        let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("test fixture inserted an Expression statement above");
        };
        let HirExprKind::Call(c) = &e.kind else {
            unreachable!("test fixture inserted a Call above");
        };
        assert!(
            matches!(c.args[0].kind, HirExprKind::HeapAlloc(_)),
            "arg to async borrowed param must stay HeapAlloc; got {:?}",
            c.args[0].kind
        );
    }
}
