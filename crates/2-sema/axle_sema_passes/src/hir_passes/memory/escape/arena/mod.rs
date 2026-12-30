//! Arena promotion — the second-pass rewrite, after
//! [`crate::hir_passes::memory::escape::promoter::StackPromoter`].
//!
//! For each `HeapAlloc` the stack pass left behind, the escape is classified
//! frame escape or scope-escape-only; a scope-only alloc becomes `ArenaAlloc`.
//! Codegen lowers it to the inlined bump of the arena cursor, and the using
//! function reclaims the storage in bulk with `axle_arena_reset_to_mark`: a mark
//! taken in the entry block, rewound on every exit edge and every unwind edge.
//!
//! The rails are the miscompile boundary: a value the frame still reaches at exit
//! must not join the arena, or the rewind recycles it under a live reference. So
//! stdlib handle classes (the runtime mints and owns them), values leaving a
//! conditional branch and values visible in a lambda all stay on the heap. A class
//! whose teardown does something is promoted with a finalizer registered at the
//! allocation site (`axle_arena_push_finalizer`) that the rewinding scope drains;
//! one whose destructor cannot be named stays on the heap.
//!
//! A closure captures only by-value scalars and `Shared<T>` handles: sema refuses
//! any other capture (E0731). Neither can carry an arena pointer — a scalar names
//! no storage, and a `Shared<T>` is a `SharedAlloc` this pass never rewrites — so
//! a capture is not an escape position here.
//!
//! Entry `promote_arena_allocations`. The teardown lookup is the shared
//! [`super::owned_util::ClassTeardowns`] and the origin map the shared
//! [`super::OriginMap`], so the stack and arena passes read one alias graph.
//! Submodules: [`frame_escape`] (`FrameWalker` + `collect_frame_escape`) and
//! [`promote`] (`ArenaPromoter`).
//!
//! An inlined container whose owned children are all single-write leaves is
//! promoted with no finalizer and its children with it
//! ([`super::owned_arena`]): the rewind that reclaims the container reclaims what
//! its destructor would have freed. Every other container keeps its children on
//! the heap, because a child stored into a field is `libc::free`d by the
//! container's destructor, which a rewind runs from the registered finalizer.
//!
//! The rewind is a rewind to the position the frame inherited, never a release
//! of the whole pool, so the arena's storage lives exactly as long as the frame
//! that bumped it — which is why only a scope-escape-only allocation, and never a
//! frame escape, may join it.

mod frame_escape;
mod promote;

use axle_hir::program::HirProgram;
use axle_hir::visitor::HirVisitMut;

use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::overwritten_fields::OverwrittenFields;
use super::owned_arena::ArenaChildHosts;
use super::owned_graph::OwnedGraphInputs;
use super::owned_util::ClassTeardowns;
use frame_escape::collect_frame_escape;
use promote::ArenaPromoter;

/// Promote every scope-only-escaped `HeapAlloc` to `ArenaAlloc`.
/// Must run **after** `super::promote_stack_allocations` — the
/// stack pass clears the trivially-non-escaping case first, and
/// [`super::owned_stack`] has already stack-promoted the owned children of
/// non-escaping inlined containers, so this pass classifies only the allocs
/// that escape their block but not their frame (borrowed ctor args, loop-body
/// scopes, …).
pub(super) fn promote_arena_allocations(program: &mut HirProgram, facts: &OwnershipFacts) {
    let teardowns = ClassTeardowns::of_program(program);
    let overwritten = OverwrittenFields::of_program(program);
    // Lambdas are skipped: their bodies run in a captured-environment frame whose
    // captures this pass does not model.
    let HirProgram {
        functions,
        types,
        stdlib_handle_classes,
        ..
    } = program;
    let inputs = OwnedGraphInputs {
        types: types.as_slice(),
        teardowns: &teardowns,
        stdlib_handle_classes: &*stdlib_handle_classes,
        overwritten: &overwritten,
    };

    for f in functions.iter_mut() {
        if !f.is_rewritable_body() {
            continue;
        }
        // Planned once per body, after the stack twin has taken its containers
        // and before the fixpoint reads which stores hold a child.
        let hosts = ArenaChildHosts::of_block(&f.body, &inputs);
        let escaped = collect_frame_escape(&f.body, facts, &hosts.locals);
        ArenaPromoter {
            frame_escaped: escaped,
            teardowns: &teardowns,
            stdlib_handle_classes,
            child_hosts: hosts.locals,
        }
        .visit_block(&mut f.body);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_common::{Mutability, OwnershipKind};
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
    use axle_hir_core::positions::VariantIndex;
    use axle_hir_core::stamp::Reason;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{HirAllocStrategy, HirFunctionKind, MachineForm};

    use axle_hir::expr::{HirAllocation, HirExpr, HirExprKind, HirSpawn};
    use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};
    use axle_sema_facts::ownership::retention::OwnershipFacts;

    use super::frame_escape::EscapeRoute;
    use super::*;
    use crate::hir_passes::synth_destructors;

    fn sp() -> Span {
        Span::dummy()
    }

    fn heap_node(id: u32, ty: TypeId) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            sp(),
            HirType::HeapOwned(Box::new(HirType::User(ty))),
            HirExprKind::HeapAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
                ty,
                args: vec![],
                strategy: HirAllocStrategy::default(),
                unwind: Default::default(),
            }),
        )
    }

    fn make_program(body: HirBlock) -> HirProgram {
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            kind: HirFunctionKind::Free,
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
        promote_like_the_pipeline(&mut prog);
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
        // The allocated class has to exist: a `TypeId` with no entry in
        // `program.types` carries no facts, and a class whose facts nobody
        // wrote reads as `UserEffecting` — which is the right answer to
        // "should the arena take a class I know nothing about".
        push_empty_class(&mut prog, 0, "T");
        promote_like_the_pipeline(&mut prog);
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
    /// `standalone_alloc_promotes_to_arena`, but in a `carried_body` function:
    /// the skip must hold there, and the alloc must stay `HeapAlloc`.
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
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            body,
            span: sp(),
            carried_body: true,
            ..Default::default()
        });
        promote_like_the_pipeline(&mut prog);
        let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("test fixture inserted an Expression statement above");
        };
        assert!(
            matches!(e.kind, HirExprKind::HeapAlloc(_)),
            "carried-body scope-local alloc must stay HeapAlloc; got {:?}",
            e.kind
        );
    }

    /// A class with a user destructor **is** arena-promoted, carrying the
    /// destructor the rewind will run.
    ///
    /// The refusal is not about the class but about whether anything runs the
    /// `drop()`: every scope that rewinds runs what it registered first, so the
    /// answer is to register rather than to refuse.
    ///
    /// Both halves are asserted together on purpose: promoting *without* a
    /// stamped finalizer silently skips the `drop()`, and it would pass a test
    /// that only checked the tier.
    #[test]
    fn class_with_destructor_is_arena_promoted_carrying_its_finalizer() {
        use axle_hir_core::ids::ParamId;

        use axle_hir::program::HirParameter;
        let ty = TypeId::new(0);
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(heap_node(1, ty)),
                sp(),
            )],
            sp(),
        );
        let mut prog = make_program(body);
        // The class has to exist: `ClassFacts` holds both the verdict and the
        // destructor id, and a `TypeId` absent from `program.types` carries
        // neither — the lookup answers `UserEffecting` with no destructor (keeps
        // the heap).
        push_empty_class(&mut prog, 0, "Foo");
        // Register a destructor for the class.
        prog.push_function(HirFunction {
            kind: HirFunctionKind::Destructor {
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
        promote_like_the_pipeline(&mut prog);
        let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("test fixture inserted an Expression statement above");
        };
        let HirExprKind::ArenaAlloc(a) = &e.kind else {
            panic!(
                "a destructor costs a registration, not the tier; got {:?}",
                e.kind
            )
        };
        assert_eq!(
            a.finalizer,
            Some(FunctionId::new(1)),
            "the promoted object must carry the destructor the rewind runs"
        );
    }

    /// An `EnumCtor` whose payload is a heap object, returned from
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
                variant_index: VariantIndex::new(0),
                discriminant: 0,
                payload: vec![payload],
            },
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(enum_ctor)), sp())],
            sp(),
        );
        let mut prog = make_program(body);
        promote_like_the_pipeline(&mut prog);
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

    /// A heap object passed to a machine callee whose
    /// parameter is `Borrowed` must NOT be arena-promoted: the argument
    /// is moved into the persistent coroutine frame, so an arena pointer
    /// would dangle once the caller frame's arena resets.
    #[test]
    fn arg_to_machine_borrowed_param_stays_heap() {
        use axle_hir_core::ids::ParamId;

        use axle_hir::expr::{HirCallExpr, HirCallTarget};
        use axle_hir::program::HirParameter;

        // OwnershipKind is already imported at the test-module top.
        let ty = TypeId::new(0);
        // Callee fid 1 is machine with one Borrowed object parameter.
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
            kind: HirFunctionKind::Free,
            id: FunctionId::new(1),
            name: "fetch".into(),
            machine: MachineForm::Unlowered,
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
        promote_like_the_pipeline(&mut prog);
        let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("test fixture inserted an Expression statement above");
        };
        let HirExprKind::Call(c) = &e.kind else {
            unreachable!("test fixture inserted a Call above");
        };
        assert!(
            matches!(c.args[0].kind, HirExprKind::HeapAlloc(_)),
            "arg to machine borrowed param must stay HeapAlloc; got {:?}",
            c.args[0].kind
        );
    }

    /// Register an empty class `TypeId(idx)` so `build_ctor_ownership`'s
    /// `TypeId`-indexed map has a slot for it.
    fn push_empty_class(prog: &mut HirProgram, idx: u32, name: &str) {
        prog.types.push((
            TypeId::new(idx),
            HirTypeDef::Class {
                name: name.into(),
                base: None,
                traits: Vec::new(),
                fields: Vec::new(),
                methods: Vec::new(),
                type_params: Vec::new(),
                type_args: Vec::new(),
                template_id: None,
                span: sp(),
                facts: Default::default(),
            },
        ));
    }

    /// Stamp the class facts, then promote — the order the real pipeline runs.
    ///
    /// `hir_passes::synth_destructors` writes `ClassFacts::finalization`, and its
    /// module doc pins it **before** any escape pass for exactly this reason.
    /// A fixture that skips it hands every class the conservative default
    /// (`UserEffecting`), the arena refuses the whole program, and the tests
    /// below would be asserting against a model of sema rather than against
    /// sema — the failure mode the repo's doctrine names for hand-built HIR.
    fn promote_like_the_pipeline(prog: &mut HirProgram) {
        synth_destructors::run(prog);
        let facts = OwnershipFacts::build(prog);
        promote_arena_allocations(prog, &facts);
    }

    /// Push a constructor for `class` with a single value parameter of the
    /// given ownership (plus the implicit `self` receiver at index 0).
    fn push_ctor(prog: &mut HirProgram, fid: u32, class: TypeId, value_own: OwnershipKind) {
        use axle_hir_core::ids::ParamId;

        use axle_hir::program::HirParameter;
        prog.push_function(HirFunction {
            kind: HirFunctionKind::Constructor {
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
    /// at the per-frame arena reset. Drives the constructor-argument retention path.
    #[test]
    fn own_ctor_arg_child_stays_heap() {
        let box_ty = TypeId::new(0);
        let inner = heap_node(2, TypeId::new(1));
        let box_alloc = HirExpr::new(
            HirNodeId::new(3),
            sp(),
            HirType::HeapOwned(Box::new(HirType::User(box_ty))),
            HirExprKind::HeapAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: Some(FunctionId::new(1)),
                ty: box_ty,
                args: vec![inner],
                strategy: Default::default(),
                unwind: Default::default(),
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
            use axle_hir_core::ids::ParamId;
            prog.push_function(HirFunction {
                kind: HirFunctionKind::Destructor {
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
        promote_like_the_pipeline(&mut prog);
        let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("test fixture inserted an Expression statement above");
        };
        // The container reaches the arena and registers its teardown.
        let HirExprKind::ArenaAlloc(a) = &e.kind else {
            panic!(
                "a destructor costs a registration, not the tier; got {:?}",
                e.kind
            )
        };
        assert!(
            a.finalizer.is_some(),
            "a promoted non-trivial class must carry the destructor the rewind runs; without one the `drop()` is skipped exactly the way the old blanket refusal existed to prevent"
        );
        // The invariant registration rests on: the child the container **owns**
        // stays on the heap, or the container's destructor would hand an arena
        // pointer to `libc::free`. `escape::place_ctor_arg` frame-escapes an
        // `own` argument for exactly this reason.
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
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: Some(FunctionId::new(1)),
                ty: box_ty,
                args: vec![inner],
                strategy: Default::default(),
                unwind: Default::default(),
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
        promote_like_the_pipeline(&mut prog);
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

    /// Wrap `inner` as the tail result of a value-position `Block`.
    fn block_value(inner: HirExpr, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(100),
            sp(),
            ty,
            HirExprKind::Block(Box::new(HirBlock::with_result(vec![], inner, sp()))),
        )
    }

    /// A `let x = { new T() }` whose binding does not escape arena-
    /// promotes the block-tail alloc: the nested block tail is not
    /// auto-marked frame (`is_fn_body_tail`), and the `OriginMap` `Block`
    /// arm keeps `x` tied to the alloc so a later escape would still catch it.
    #[test]
    fn block_tail_alloc_promotes_to_arena_when_binding_local() {
        let ty = TypeId::new(0);
        let obj_ty = HirType::HeapOwned(Box::new(HirType::User(ty)));
        let init = block_value(heap_node(1, ty), obj_ty.clone());
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local: LocalId::new(0),
                name: "x".into(),
                ty: obj_ty,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let body = HirBlock::new(vec![decl], sp());
        let mut prog = make_program(body);
        push_empty_class(&mut prog, 0, "T");
        promote_like_the_pipeline(&mut prog);
        let HirStmtKind::VariableDecl(v) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("fixture inserted a VariableDecl");
        };
        let init = v.init.as_ref().expect("decl has an init");
        let HirExprKind::Block(b) = &init.kind else {
            unreachable!("init is a value-position block");
        };
        let tail = b.result.as_ref().expect("block has a tail result");
        assert!(
            matches!(tail.kind, HirExprKind::ArenaAlloc(_)),
            "a non-escaping block-tail alloc must promote to arena; got {:?}",
            tail.kind
        );
    }

    /// `return { new T() }` keeps the block-tail alloc on
    /// the heap: `collect_alloc_ids` peels the value-position block to its
    /// tail, so a returned block value never leaves an arena pointer dangling
    /// once the frame's arena resets.
    #[test]
    fn returned_block_tail_alloc_stays_heap() {
        let ty = TypeId::new(0);
        let obj_ty = HirType::HeapOwned(Box::new(HirType::User(ty)));
        let blk = block_value(heap_node(1, ty), obj_ty);
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(blk)), sp())],
            sp(),
        );
        let mut prog = make_program(body);
        promote_like_the_pipeline(&mut prog);
        let HirStmtKind::Return(Some(e)) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("fixture inserted a Return(Some(_))");
        };
        let HirExprKind::Block(b) = &e.kind else {
            unreachable!("returned a value-position block");
        };
        let tail = b.result.as_ref().expect("block has a tail result");
        assert!(
            matches!(tail.kind, HirExprKind::HeapAlloc(_)),
            "a returned block-tail alloc must stay HeapAlloc; got {:?}",
            tail.kind
        );
    }

    /// The branches of a conditional value are tied all-or-nothing:
    /// `return cond ? new A() : new B()` keeps BOTH branch allocs on the
    /// heap. The conditional's value crosses the function boundary, so an
    /// arena pointer in either branch would dangle; neither is arena-promoted
    /// (if one branch escapes, none are — here both do).
    #[test]
    fn conditional_branches_both_stay_heap_all_or_nothing() {
        let ty = TypeId::new(0);
        let cond = HirExpr::new(
            HirNodeId::new(4),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let tern = HirExpr::new(
            HirNodeId::new(3),
            sp(),
            HirType::HeapOwned(Box::new(HirType::User(ty))),
            HirExprKind::Ternary(axle_hir::expr::HirConditional {
                cond: Box::new(cond),
                then_expr: Box::new(heap_node(1, ty)),
                else_expr: Box::new(heap_node(2, ty)),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(tern)), sp())],
            sp(),
        );
        let mut prog = make_program(body);
        promote_like_the_pipeline(&mut prog);
        let HirStmtKind::Return(Some(e)) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("fixture inserted a Return(Some(_))");
        };
        let HirExprKind::Ternary(t) = &e.kind else {
            unreachable!("returned a ternary");
        };
        assert!(
            matches!(t.then_expr.kind, HirExprKind::HeapAlloc(_))
                && matches!(t.else_expr.kind, HirExprKind::HeapAlloc(_)),
            "both conditional branches must stay HeapAlloc (all-or-nothing); got then={:?} else={:?}",
            t.then_expr.kind,
            t.else_expr.kind
        );
    }

    /// Escaping-guard preserved — a `spawn(new T())` argument crosses the
    /// thread boundary and must stay HeapAlloc: the thunk reads it after the
    /// spawning frame's arena resets, so the arena refinement must not
    /// promote it.
    #[test]
    fn spawned_alloc_stays_heap() {
        let ty = TypeId::new(0);
        let spawn = HirExpr::new(
            HirNodeId::new(2),
            sp(),
            HirType::Unit,
            HirExprKind::Spawn(HirSpawn::task(Box::new(heap_node(1, ty)))),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(spawn), sp())],
            sp(),
        );
        let mut prog = make_program(body);
        promote_like_the_pipeline(&mut prog);
        let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("fixture inserted an Expression");
        };
        let HirExprKind::Spawn(spawn) = &e.kind else {
            unreachable!("spawn expression");
        };
        assert!(
            matches!(spawn.call.kind, HirExprKind::HeapAlloc(_)),
            "a spawned alloc must stay HeapAlloc; got {:?}",
            spawn.call.kind
        );
    }

    /// An argument the callee **moves into an owned container** it keeps
    /// (`container_move == Consumes`) lives on inside that container past the
    /// call, so its allocation must stay heap-resident. The stack stage has
    /// always read that edge; this stage read only the `own` convention and
    /// promoted the very allocation the container goes on holding — an arena
    /// pointer the container reads after the frame reset.
    #[test]
    fn arg_moved_into_a_container_stays_heap() {
        use axle_hir_core::ids::ParamId;
        use axle_hir_core::verdict::ContainerMove;

        use axle_hir::expr::{HirCallExpr, HirCallTarget};
        use axle_hir::program::HirParameter;
        let ty = TypeId::new(0);
        let call = HirExpr::new(
            HirNodeId::new(2),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: vec![heap_node(1, ty)],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
            sp(),
        );
        let mut prog = make_program(body);
        // The callee: `borrow` by convention, yet it stores the argument into
        // a container slot it owns.
        prog.push_function(HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(1),
            name: "push".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "v".into(),
                ty: HirType::HeapOwned(Box::new(HirType::User(ty))),
                ownership: OwnershipKind::Borrowed,
                container_move: ContainerMove::Consumes,
                span: sp(),
                ..Default::default()
            }],
            span: sp(),
            ..Default::default()
        });
        promote_like_the_pipeline(&mut prog);
        let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("fixture inserted an Expression");
        };
        let HirExprKind::Call(c) = &e.kind else {
            unreachable!("fixture inserted a Call");
        };
        assert!(
            matches!(c.args[0].kind, HirExprKind::HeapAlloc(_)),
            "an argument moved into an owned container must stay HeapAlloc; got {:?}",
            c.args[0].kind
        );
    }

    /// The arena's verdicts over `prog`, read off the decision journal.
    fn arena_verdicts(prog: &mut HirProgram) -> Vec<Decision> {
        let journal = recorder().expect("a fresh thread is not recording");
        promote_like_the_pipeline(prog);
        journal
            .take()
            .into_iter()
            .filter(|d| d.subject == Subject::AllocationTier && d.detail.starts_with("the arena"))
            .collect()
    }

    /// A refusal names the route that ruled the value out, so the journal says
    /// why the arena did not take it.
    #[test]
    fn test_arena_journal_names_the_route_of_a_returned_allocation() {
        let ty = TypeId::new(0);
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(heap_node(1, ty))),
                sp(),
            )],
            sp(),
        );
        let mut prog = make_program(body);
        push_empty_class(&mut prog, 0, "T");
        let verdicts = arena_verdicts(&mut prog);
        let [verdict] = verdicts.as_slice() else {
            panic!("one allocation, one verdict; got {verdicts:?}");
        };
        assert_eq!(verdict.node, Some(HirNodeId::new(1)));
        assert_eq!(verdict.outcome, Outcome::Declined(Blocker::EscapesFrame));
        assert!(verdict.detail.contains("returned"), "{}", verdict.detail);
    }

    /// Every allocation the promoter reaches is filed, promoted or refused, so a
    /// site the journal does not name was never reached.
    #[test]
    fn test_arena_journal_files_a_taken_allocation() {
        let ty = TypeId::new(0);
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(heap_node(1, ty)),
                sp(),
            )],
            sp(),
        );
        let mut prog = make_program(body);
        push_empty_class(&mut prog, 0, "T");
        let verdicts = arena_verdicts(&mut prog);
        let [verdict] = verdicts.as_slice() else {
            panic!("one allocation, one verdict; got {verdicts:?}");
        };
        assert_eq!(verdict.outcome, Outcome::Applied(Reason::ScopeEscapeOnly));
    }

    /// Each escape position files its own route: a thrown value and a handed-on
    /// spawn are told apart from a returned one.
    #[test]
    fn test_arena_journal_routes_are_distinct_per_position() {
        let routes = [
            EscapeRoute::Returned,
            EscapeRoute::Thrown,
            EscapeRoute::KeptByTheCallee,
            EscapeRoute::CrossesToAnotherTask,
            EscapeRoute::StoredOutsideTheFrame,
            EscapeRoute::FreedByItsContainer,
            EscapeRoute::ReassignedIntoAnEscapingName,
            EscapeRoute::HeldByAnEscapingContainer,
        ];
        let details: HashSet<&str> = routes.iter().map(|route| route.detail()).collect();
        assert_eq!(details.len(), routes.len());
    }
}
