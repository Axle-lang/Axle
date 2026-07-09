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
mod frame_util;
mod promote;

mod container_record;

use crate::hir_shared::ownership_facts::OwnershipFacts;
use axle_hir::visitor::{walk_hir_stmt, HirVisit, HirVisitMut};
use axle_hir::{
    FunctionId, HirBlock, HirExprKind, HirNodeId, HirProgram, HirStmt, HirStmtKind, HirTypeDef,
    LocalId, TypeId,
};
use std::collections::{HashMap, HashSet};

use container_record::record_container_bindings;
use escape::collect_frame_escape;
use promote::ArenaPromoter;

use axle_hir::HirFunctionKind;

/// Promote every scope-only-escaped `HeapAlloc` to `ArenaAlloc`.
/// Must run **after** `super::promote_stack_allocations` — the
/// stack pass clears the trivially-non-escaping case first, leaving
/// only allocs that escape SOMEWHERE for this pass to classify.
pub(super) fn promote_arena_allocations(program: &mut HirProgram, facts: &OwnershipFacts) {
    let classes_with_dtor = collect_destructor_classes(program);
    let HirProgram {
        functions,
        lambdas,
        stdlib_handle_classes,
        inlined_ctor_sites,
        types,
        arena_container_bindings,
        ..
    } = program;

    let mut bindings: HashSet<(FunctionId, LocalId)> = HashSet::new();
    for f in functions.iter_mut() {
        // Skip async / native / carried — async bodies are state-machine-
        // lowered later and their alloc lifetimes don't follow the
        // synchronous function-exit reset model; native fns have no body;
        // a carried stdlib body already had its drop/free statements placed
        // against the un-promoted shape at stdlib build time, so promoting a
        // `HeapAlloc` to `ArenaAlloc` here would free it via `axle_arena_reset`
        // and desync that cleanup — the same reason the stack pass,
        // `refcount_balance`, and `drop_insertion` all skip `carried_body`.
        if f.is_async || f.is_native || f.carried_body {
            continue;
        }
        // The two facts the guard lift (`escape::owned_field_promotable`)
        // needs: which locals are inlined owned containers, and which of
        // their fields are written exactly once.
        let inlined_locals = collect_inlined_container_locals(&f.body, inlined_ctor_sites);
        let single_write = collect_single_write_fields(&f.body);
        let frame = collect_frame_escape(&f.body, facts, &inlined_locals, &single_write);
        ArenaPromoter::new(frame, &classes_with_dtor, stdlib_handle_classes)
            .visit_block(&mut f.body);
        // After promotion: record any inlined container whose owned graph
        // is now *fully* arena — the atomic promote ⟺ dtor-elide signal.
        record_container_bindings(f.id, &f.body, inlined_ctor_sites, types, &mut bindings);
    }
    *arena_container_bindings = bindings;
    // Lambdas are intentionally skipped: they execute in a captured-
    // environment frame, and arena promotion inside their bodies is
    // gated on the closure / capture analysis. Touching `lambdas` here
    // would be a no-op — the loop is omitted entirely.
    let _ = lambdas;
}

/// Local slots bound by a `let` whose init is an allocation node that
/// `ctor_inline` rewrote (its id is in `inlined_ctor_sites`). These are
/// the inlined owned containers whose field stores may be arena-tied.
fn collect_inlined_container_locals(
    block: &HirBlock,
    inlined_ctor_sites: &HashSet<HirNodeId>,
) -> HashSet<u32> {
    struct Collect<'a> {
        sites: &'a HashSet<HirNodeId>,
        out: HashSet<u32>,
    }
    impl HirVisit for Collect<'_> {
        fn visit_stmt(&mut self, s: &HirStmt) {
            if let HirStmtKind::VariableDecl(d) = &s.kind {
                if let Some(init) = &d.init {
                    if self.sites.contains(&init.id) {
                        self.out.insert(d.local.0);
                    }
                }
            }
            walk_hir_stmt(self, s);
        }
    }
    let mut c = Collect {
        sites: inlined_ctor_sites,
        out: HashSet::new(),
    };
    c.visit_block(block);
    c.out
}

/// `(local, field_index)` pairs written **exactly once** in the body.
/// A field written more than once (a reassignment) is excluded, so the
/// guard lift never arena-promotes a value `field_reclaim` would later
/// `libc::free` on reassignment.
fn collect_single_write_fields(block: &HirBlock) -> HashSet<(u32, u32)> {
    struct Count {
        counts: HashMap<(u32, u32), usize>,
    }
    impl Count {
        fn tally(&mut self, target: &axle_hir::HirLValue) {
            if let axle_hir::HirLValue::Field {
                receiver, index, ..
            } = target
            {
                if let HirExprKind::Local(id) = &receiver.kind {
                    *self.counts.entry((id.0, *index)).or_insert(0) += 1;
                }
            }
        }
    }
    impl HirVisit for Count {
        fn visit_expr(&mut self, e: &axle_hir::HirExpr) {
            match &e.kind {
                HirExprKind::Assign(a) => self.tally(&a.target),
                HirExprKind::Compound(c) => self.tally(&c.target),
                _ => {}
            }
            axle_hir::visitor::walk_hir_expr(self, e);
        }
    }
    let mut c = Count {
        counts: HashMap::new(),
    };
    c.visit_block(block);
    c.counts
        .into_iter()
        .filter_map(|(k, n)| (n == 1).then_some(k))
        .collect()
}

/// A `HeapOwned<class>` field's class id, for the owned-graph checks
/// (`None` for a POD / buffer / shared / borrow field). Kept next to the
/// pass that reads it; mirrors `frame_util::is_heap_owned_object`.
fn owned_heap_field_class(ty: &axle_hir::HirType) -> Option<TypeId> {
    match ty {
        axle_hir::HirType::HeapOwned(inner) => inner.peel_class_id(),
        _ => None,
    }
}

/// Owned-heap field indices of a class/exception type-def, in layout
/// order. Empty for a non-aggregate.
fn owned_heap_field_indices(types: &[(TypeId, HirTypeDef)], class: TypeId) -> Vec<u32> {
    let Some((_, def)) = types.get(class.0 as usize) else {
        return Vec::new();
    };
    let fields = match def {
        HirTypeDef::Class { fields, .. } | HirTypeDef::Exception { fields, .. } => fields,
        _ => return Vec::new(),
    };
    fields
        .iter()
        .enumerate()
        .filter(|(_, f)| owned_heap_field_class(&f.ty).is_some())
        .map(|(i, _)| i as u32)
        .collect()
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
    use crate::hir_shared::ownership_facts::OwnershipFacts;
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
        let facts = OwnershipFacts::build(&prog);
        promote_arena_allocations(&mut prog, &facts);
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
        let facts = OwnershipFacts::build(&prog);
        promote_arena_allocations(&mut prog, &facts);
        let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("test fixture inserted an Expression statement above");
        };
        assert!(
            matches!(e.kind, HirExprKind::ArenaAlloc(_)),
            "scope-local alloc must promote to ArenaAlloc; got {:?}",
            e.kind
        );
    }

    /// The same scope-local, arena-promotable `HeapAlloc` as
    /// `standalone_alloc_promotes_to_arena`, but in a `carried_body`
    /// function, must stay `HeapAlloc`: its drop/free statements were
    /// placed against the un-promoted shape at stdlib build time, so
    /// promoting it here would free it via `axle_arena_reset` and desync
    /// that cleanup — the skip the stack pass / `refcount_balance` /
    /// `drop_insertion` already honour.
    #[test]
    fn carried_alloc_stays_heap() {
        let ty = TypeId::new(0);
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(heap_node(1, ty)),
                sp(),
            )],
            sp(),
        );
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            body,
            span: sp(),
            carried_body: true,
            ..Default::default()
        });
        let facts = OwnershipFacts::build(&prog);
        promote_arena_allocations(&mut prog, &facts);
        let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("test fixture inserted an Expression statement above");
        };
        assert!(
            matches!(e.kind, HirExprKind::HeapAlloc(_)),
            "carried-body scope-local alloc must stay HeapAlloc; got {:?}",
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
        let facts = OwnershipFacts::build(&prog);
        promote_arena_allocations(&mut prog, &facts);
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
        let facts = OwnershipFacts::build(&prog);
        promote_arena_allocations(&mut prog, &facts);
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
        let facts = OwnershipFacts::build(&prog);
        promote_arena_allocations(&mut prog, &facts);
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

    /// Register an empty class `TypeId(idx)` so `build_ctor_ownership`'s
    /// `TypeId.0`-indexed map has a slot for it.
    fn push_empty_class(prog: &mut HirProgram, idx: u32, name: &str) {
        prog.types.push((
            TypeId::new(idx),
            axle_hir::HirTypeDef::Class {
                name: name.into(),
                base: None,
                traits: Vec::new(),
                fields: Vec::new(),
                methods: Vec::new(),
                type_params: Vec::new(),
                type_args: Vec::new(),
                template_id: None,
                span: sp(),
            },
        ));
    }

    /// Push a constructor for `class` with a single value parameter of the
    /// given ownership (plus the implicit `self` receiver at index 0).
    fn push_ctor(prog: &mut HirProgram, fid: u32, class: TypeId, value_own: OwnershipKind) {
        use axle_hir::{HirParameter, ParamId};
        prog.push_function(HirFunction {
            kind: axle_hir::HirFunctionKind::Constructor {
                class,
                self_param: ParamId::new(0),
            },
            id: FunctionId::new(fid),
            name: "Box::__ctor".into(),
            params: vec![
                HirParameter {
                    id: ParamId::new(0),
                    name: "self".into(),
                    ty: HirType::HeapOwned(Box::new(HirType::User(class))),
                    ownership: OwnershipKind::Borrowed,
                    span: sp(),
                    ..Default::default()
                },
                HirParameter {
                    id: ParamId::new(1),
                    name: "value".into(),
                    ty: HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1)))),
                    ownership: value_own,
                    span: sp(),
                    ..Default::default()
                },
            ],
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        });
    }

    /// A `new Inner()` passed as the `own` argument of a `new Box(..)`
    /// allocation must stay `HeapAlloc`: the box's destructor will
    /// `libc::free` the field, so an arena pointer there would double-free
    /// at the per-frame arena reset. Drives the `ctor_retains_arg` path.
    #[test]
    fn own_ctor_arg_child_stays_heap() {
        let box_ty = TypeId::new(0);
        let inner = heap_node(2, TypeId::new(1));
        let box_alloc = HirExpr::new(
            HirNodeId::new(3),
            sp(),
            HirType::HeapOwned(Box::new(HirType::User(box_ty))),
            HirExprKind::HeapAlloc(HirAllocation {
                ty: box_ty,
                args: vec![inner],
                strategy: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(box_alloc), sp())],
            sp(),
        );
        let mut prog = make_program(body);
        push_empty_class(&mut prog, 0, "Box");
        push_empty_class(&mut prog, 1, "Inner");
        push_ctor(&mut prog, 1, box_ty, OwnershipKind::Owned);
        // A class owning an `own` field has a synthesised destructor, which
        // keeps the container itself off the arena — register one so the
        // fixture matches the real pipeline.
        {
            use axle_hir::ParamId;
            prog.push_function(HirFunction {
                kind: axle_hir::HirFunctionKind::Destructor {
                    class: box_ty,
                    self_param: ParamId::new(0),
                },
                id: FunctionId::new(2),
                name: "Box::__dtor".into(),
                body: HirBlock::new(vec![], sp()),
                span: sp(),
                ..Default::default()
            });
        }
        let facts = OwnershipFacts::build(&prog);
        promote_arena_allocations(&mut prog, &facts);
        let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("test fixture inserted an Expression statement above");
        };
        let HirExprKind::HeapAlloc(a) = &e.kind else {
            unreachable!("a class with a destructor is never arena-promoted");
        };
        assert!(
            matches!(a.args[0].kind, HirExprKind::HeapAlloc(_)),
            "own ctor-arg child must stay HeapAlloc; got {:?}",
            a.args[0].kind
        );
    }

    /// A `new Inner()` passed as a `borrow` constructor argument is tied to
    /// the (scope-only) container's lifetime and arena-promoted with it:
    /// the box does not retain it, so no per-object free reclaims it.
    #[test]
    fn borrow_ctor_arg_child_promotes_to_arena() {
        let box_ty = TypeId::new(0);
        let inner = heap_node(2, TypeId::new(1));
        let box_alloc = HirExpr::new(
            HirNodeId::new(3),
            sp(),
            HirType::HeapOwned(Box::new(HirType::User(box_ty))),
            HirExprKind::HeapAlloc(HirAllocation {
                ty: box_ty,
                args: vec![inner],
                strategy: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(box_alloc), sp())],
            sp(),
        );
        let mut prog = make_program(body);
        push_empty_class(&mut prog, 0, "Box");
        push_empty_class(&mut prog, 1, "Inner");
        push_ctor(&mut prog, 1, box_ty, OwnershipKind::Borrowed);
        let facts = OwnershipFacts::build(&prog);
        promote_arena_allocations(&mut prog, &facts);
        let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("test fixture inserted an Expression statement above");
        };
        let HirExprKind::ArenaAlloc(a) = &e.kind else {
            unreachable!("the container box alloc is a standalone scope-only alloc");
        };
        assert!(
            matches!(a.args[0].kind, HirExprKind::ArenaAlloc(_)),
            "borrow ctor-arg child shares the container arena; got {:?}",
            a.args[0].kind
        );
    }
}
