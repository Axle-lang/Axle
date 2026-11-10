//! Unit tests for escape analysis — covers `EscapeCollector`
//! marking rules + `StackPromoter` rewrite contract.

use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir::expr::HirCallTarget;
use axle_hir::{
    AccessBytes, ArraySize, BoundsCheckPolicy, FunctionId, HirAllocStrategy, HirBlock, HirExpr,
    HirExprKind, HirFunction, HirFunctionKind, HirLenSource, HirNodeId, HirProgram, HirSpawn,
    HirStmt, HirStmtKind, HirType, IndexSignedness, TypeId,
};

use super::{promote_stack_allocations, stamp_escapes};

fn sp() -> Span {
    Span::dummy()
}

fn heap_node(id: u32, ty: TypeId) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(id),
        sp(),
        HirType::HeapOwned(Box::new(HirType::User(ty))),
        HirExprKind::HeapAlloc(axle_hir::HirAllocation {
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

fn make_program_with_body(body: HirBlock) -> HirProgram {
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

/// The two halves in the order the pipeline runs them.
///
/// The promotion reads a stamp it does not write. Calling it alone is a
/// configuration the schedule refuses (`escape_promote` requires
/// `escape_analyse`), and a test that did so would be measuring the default
/// verdict rather than the pass.
fn analyse_then_promote(prog: &mut axle_hir::HirProgram) {
    stamp_escapes(prog);
    promote_stack_allocations(prog);
}

#[test]
fn non_returned_heap_alloc_becomes_stack_alloc() {
    let ty = TypeId::new(0);
    let alloc = heap_node(1, ty);
    // `new Foo()` used as a stmt-expression (not returned, not passed anywhere).
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Expression(alloc), sp())],
        sp(),
    );
    let mut prog = make_program_with_body(body);
    analyse_then_promote(&mut prog);
    let stmt = &prog.functions[0].body.stmts[0];
    if let HirStmtKind::Expression(e) = &stmt.kind {
        assert!(
            matches!(e.kind, HirExprKind::StackAlloc(_)),
            "expected StackAlloc, got {:?}",
            e.kind
        );
    } else {
        panic!("expected Expression stmt");
    }
}

#[test]
fn returned_heap_alloc_stays_heap_alloc() {
    let ty = TypeId::new(0);
    let alloc = heap_node(2, ty);
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Return(Some(alloc)), sp())],
        sp(),
    );
    let mut prog = make_program_with_body(body);
    analyse_then_promote(&mut prog);
    let stmt = &prog.functions[0].body.stmts[0];
    if let HirStmtKind::Return(Some(e)) = &stmt.kind {
        assert!(
            matches!(e.kind, HirExprKind::HeapAlloc(_)),
            "returned alloc must remain HeapAlloc"
        );
    } else {
        panic!("expected Return stmt");
    }
}

#[test]
fn call_arg_heap_alloc_stays_heap_alloc() {
    use axle_hir::expr::HirCallTarget;
    let ty = TypeId::new(0);
    let alloc = heap_node(3, ty);
    let call = HirExpr::new(
        HirNodeId::new(99),
        sp(),
        HirType::Unit,
        HirExprKind::Call(axle_hir::HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![alloc],
            callee_span: sp(),
            effect: Default::default(),
        }),
    );
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
        sp(),
    );
    let mut prog = make_program_with_body(body);
    analyse_then_promote(&mut prog);
    let stmt = &prog.functions[0].body.stmts[0];
    if let HirStmtKind::Expression(e) = &stmt.kind {
        if let HirExprKind::Call(c) = &e.kind {
            assert!(
                matches!(c.args[0].kind, HirExprKind::HeapAlloc(_)),
                "call arg must remain HeapAlloc"
            );
        } else {
            panic!("expected Call");
        }
    }
}

/// Passing a `HeapAlloc` to a callee whose param is `Borrowed` /
/// `Mutable` must NOT mark it as escaped — the callee can't outlive
/// the call. Without this, `manhattan(p: Point)` would force every
/// `new Point(…)` argument onto the heap.
#[test]
fn call_arg_to_borrowed_param_promotes_to_stack() {
    use axle_common::OwnershipKind;
    use axle_hir::expr::HirCallTarget;
    use axle_hir::{HirParameter, ParamId};

    let ty = TypeId::new(0);
    let alloc = heap_node(7, ty);
    let call = HirExpr::new(
        HirNodeId::new(101),
        sp(),
        HirType::Unit,
        HirExprKind::Call(axle_hir::HirCallExpr {
            // Caller is fid=0, callee is a separate fid=1 with a Borrowed param.
            target: HirCallTarget::Function(FunctionId::new(1)),
            args: vec![alloc],
            callee_span: sp(),
            effect: Default::default(),
        }),
    );
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
        sp(),
    );
    let mut prog = make_program_with_body(body);
    // Push a callee `manhattan(p: Point)` with a Borrowed param.
    prog.push_function(HirFunction {
        kind: HirFunctionKind::Free,
        id: FunctionId::new(1),
        name: "manhattan".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: HirType::User(ty),
            ownership: OwnershipKind::Borrowed,
            span: sp(),
            ..Default::default()
        }],
        body: HirBlock::new(vec![], sp()),
        span: sp(),
        ..Default::default()
    });

    analyse_then_promote(&mut prog);
    let stmt = &prog.functions[0].body.stmts[0];
    let HirStmtKind::Expression(e) = &stmt.kind else {
        panic!("expected Expression stmt");
    };
    let HirExprKind::Call(c) = &e.kind else {
        panic!("expected Call");
    };
    assert!(
        matches!(c.args[0].kind, HirExprKind::StackAlloc(_)),
        "Borrowed-param arg must be promoted to StackAlloc; got {:?}",
        c.args[0].kind
    );
}

/// Build `fn f() { new Pair(new Wrap()); }` where `Pair`'s constructor
/// takes its `Wrap` argument with ownership `arg_own`. `Pair` is registered
/// as a class + its constructor as a `HirFunction`, and the site is stamped
/// with that constructor (`ctor_fid`) exactly as the front-end stamps a real
/// one, so the constructor-argument verdict reads its params.
fn pair_wrap_prog(arg_own: axle_common::OwnershipKind) -> HirProgram {
    use axle_common::OwnershipKind;
    use axle_hir::{HirFunctionKind, HirParameter, HirTypeDef, ParamId};

    let empty_class = |name: &str, methods: Vec<FunctionId>| HirTypeDef::Class {
        name: name.into(),
        base: None,
        traits: vec![],
        fields: vec![],
        methods,
        type_params: vec![],
        type_args: vec![],
        template_id: None,
        span: sp(),
        facts: Default::default(),
    };
    let mut prog = HirProgram::new();
    let wrap = prog.push_type(empty_class("Wrap", vec![]));
    let pair = prog.push_type(empty_class("Pair", vec![FunctionId::new(1)]));

    // `fn f()` — the allocation site: `new Pair(new Wrap())` as a stmt-expr.
    let inner = heap_node(2, wrap);
    let outer = HirExpr::new(
        HirNodeId::new(3),
        sp(),
        HirType::HeapOwned(Box::new(HirType::User(pair))),
        HirExprKind::HeapAlloc(axle_hir::HirAllocation {
            escape: Default::default(),
            ctor: Default::default(),
            ctor_fid: Some(FunctionId::new(1)),
            ty: pair,
            args: vec![inner],
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
        }),
    );
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Expression(outer), sp())],
        sp(),
    );
    prog.push_function(HirFunction {
        kind: HirFunctionKind::Free,
        id: FunctionId::new(0),
        name: "f".into(),
        body,
        span: sp(),
        ..Default::default()
    });
    // `Pair`'s constructor: params `[self: Pair (Mutable), a: Wrap (arg_own)]`.
    prog.push_function(HirFunction {
        kind: HirFunctionKind::Constructor {
            class: pair,
            self_param: ParamId::new(0),
        },
        id: FunctionId::new(1),
        name: "Pair::__ctor".into(),
        params: vec![
            HirParameter {
                id: ParamId::new(0),
                name: "self".into(),
                ty: HirType::User(pair),
                ownership: OwnershipKind::Mutable,
                span: sp(),
                ..Default::default()
            },
            HirParameter {
                id: ParamId::new(1),
                name: "a".into(),
                ty: HirType::User(wrap),
                ownership: arg_own,
                span: sp(),
                ..Default::default()
            },
        ],
        body: HirBlock::new(vec![], sp()),
        span: sp(),
        ..Default::default()
    });
    prog
}

/// The `Wrap` argument's tier after promotion (its alloc kind).
fn ctor_arg0_kind(prog: &HirProgram) -> &HirExprKind {
    let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
        panic!("expected Expression stmt");
    };
    let (HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a)) = &e.kind else {
        panic!("expected the Pair allocation, got {:?}", e.kind);
    };
    &a.args[0].kind
}

/// A `borrow` (read-through) constructor argument is a frame-local
/// temporary and MUST stack-promote — the whole point of consulting the
/// constructor-argument verdict. Without the consult the `Wrap` stayed a
/// `HeapAlloc` and fell through to the (opaque) arena tier instead of the
/// stack.
#[test]
fn borrow_ctor_arg_becomes_stack_alloc() {
    let mut prog = pair_wrap_prog(OwnershipKind::Borrowed);
    analyse_then_promote(&mut prog);
    let kind = ctor_arg0_kind(&prog);
    assert!(
        matches!(kind, HirExprKind::StackAlloc(_)),
        "borrow read-through ctor arg must promote to StackAlloc; got {:?}",
        kind
    );
}

/// The negative guard (fails the day someone drops the retention consult):
/// an `own` constructor argument is stored into a field the container owns
/// and later frees, so stack-promoting it would dangle a frame pointer once
/// the container escapes. It MUST stay `HeapAlloc`.
#[test]
fn own_ctor_arg_stays_heap_alloc() {
    let mut prog = pair_wrap_prog(OwnershipKind::Owned);
    analyse_then_promote(&mut prog);
    let kind = ctor_arg0_kind(&prog);
    assert!(
        matches!(kind, HirExprKind::HeapAlloc(_)),
        "own (retained) ctor arg must stay HeapAlloc; got {:?}",
        kind
    );
}

/// A `HeapAlloc` passed to an `async` callee whose
/// param is `Borrowed` must stay `HeapAlloc`. Escape promotion runs
/// before async lowering, so the call is still a plain `Call`; the
/// argument is later moved into the persistent coroutine frame, so the
/// borrow convention does not bound its lifetime and stack/arena
/// promotion would dangle. The async-aware `callee_retains_arg_async`
/// guard keeps it on the heap.
#[test]
fn call_arg_to_async_borrowed_param_stays_heap_alloc() {
    use axle_common::OwnershipKind;
    use axle_hir::expr::HirCallTarget;
    use axle_hir::{HirParameter, ParamId};

    let ty = TypeId::new(0);
    let alloc = heap_node(7, ty);
    let call = HirExpr::new(
        HirNodeId::new(101),
        sp(),
        HirType::Unit,
        HirExprKind::Call(axle_hir::HirCallExpr {
            // Callee fid=1 is async with a Borrowed object param.
            target: HirCallTarget::Function(FunctionId::new(1)),
            args: vec![alloc],
            callee_span: sp(),
            effect: Default::default(),
        }),
    );
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
        sp(),
    );
    let mut prog = make_program_with_body(body);
    prog.push_function(HirFunction {
        kind: HirFunctionKind::Free,
        id: FunctionId::new(1),
        name: "fetch".into(),
        is_async: true,
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: HirType::User(ty),
            ownership: OwnershipKind::Borrowed,
            span: sp(),
            ..Default::default()
        }],
        body: HirBlock::new(vec![], sp()),
        span: sp(),
        ..Default::default()
    });

    analyse_then_promote(&mut prog);
    let stmt = &prog.functions[0].body.stmts[0];
    let HirStmtKind::Expression(e) = &stmt.kind else {
        panic!("expected Expression stmt");
    };
    let HirExprKind::Call(c) = &e.kind else {
        panic!("expected Call");
    };
    assert!(
        matches!(c.args[0].kind, HirExprKind::HeapAlloc(_)),
        "arg to async Borrowed param must remain HeapAlloc; got {:?}",
        c.args[0].kind
    );
}

/// Regression guard: an `own` param keeps the conservative
/// behaviour — the callee can transfer ownership into a
/// long-lived container, so the caller can't reuse the slot.
#[test]
fn call_arg_to_owned_param_stays_heap_alloc() {
    use axle_common::OwnershipKind;
    use axle_hir::expr::HirCallTarget;
    use axle_hir::{HirParameter, ParamId};

    let ty = TypeId::new(0);
    let alloc = heap_node(11, ty);
    let call = HirExpr::new(
        HirNodeId::new(202),
        sp(),
        HirType::Unit,
        HirExprKind::Call(axle_hir::HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(1)),
            args: vec![alloc],
            callee_span: sp(),
            effect: Default::default(),
        }),
    );
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
        sp(),
    );
    let mut prog = make_program_with_body(body);
    prog.push_function(HirFunction {
        kind: HirFunctionKind::Free,
        id: FunctionId::new(1),
        name: "consume".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: HirType::User(ty),
            ownership: OwnershipKind::Owned,
            span: sp(),
            ..Default::default()
        }],
        body: HirBlock::new(vec![], sp()),
        span: sp(),
        ..Default::default()
    });

    analyse_then_promote(&mut prog);
    let stmt = &prog.functions[0].body.stmts[0];
    let HirStmtKind::Expression(e) = &stmt.kind else {
        panic!("expected Expression stmt");
    };
    let HirExprKind::Call(c) = &e.kind else {
        panic!("expected Call");
    };
    assert!(
        matches!(c.args[0].kind, HirExprKind::HeapAlloc(_)),
        "Owned-param arg must remain HeapAlloc; got {:?}",
        c.args[0].kind
    );
}

/// Assigning a `HeapAlloc` through an `Index` l-value
/// (e.g. `obj.arr[i] = new T()`) must mark the alloc as escaped:
/// `EscapeCollector::visit_expr` must match `Index` / `Deref` as
/// well as `Field`, otherwise allocations whose lifetime escapes
/// the frame get silently stack-promoted.
#[test]
fn assign_to_index_lvalue_keeps_alloc_on_heap() {
    use axle_hir::{HirAssignExpr, HirLValue, LocalId};
    let ty = TypeId::new(0);
    let alloc = heap_node(7, ty);
    let arr_local = HirExpr::new(
        HirNodeId::new(8),
        sp(),
        HirType::HeapOwned(Box::new(HirType::User(ty))),
        HirExprKind::Local(LocalId::new(0)),
    );
    let index_at_zero = HirExpr::new(
        HirNodeId::new(9),
        sp(),
        HirType::I32,
        HirExprKind::IntLiteral(0),
    );
    let assign = HirExpr::new(
        HirNodeId::new(10),
        sp(),
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Index {
                receiver: Box::new(arr_local),
                idx: Box::new(index_at_zero),
                idx_signedness: IndexSignedness::default(),
                check: BoundsCheckPolicy::default(),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            },
            value: Box::new(alloc),
        }),
    );
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Expression(assign), sp())],
        sp(),
    );
    let mut prog = make_program_with_body(body);
    analyse_then_promote(&mut prog);
    let stmt = &prog.functions[0].body.stmts[0];
    let HirStmtKind::Expression(e) = &stmt.kind else {
        panic!("expected Expression stmt");
    };
    let HirExprKind::Assign(a) = &e.kind else {
        panic!("expected Assign");
    };
    assert!(
        matches!(a.value.kind, HirExprKind::HeapAlloc(_)),
        "alloc assigned to Index target must remain HeapAlloc; got {:?}",
        a.value.kind
    );
}

/// Assigning a `HeapAlloc` through a `Deref` l-value
/// (`*ptr = new T()`) must mark the alloc as escaped.
#[test]
fn assign_to_deref_lvalue_keeps_alloc_on_heap() {
    use axle_hir::{HirAssignExpr, HirLValue, LocalId};
    let ty = TypeId::new(0);
    let alloc = heap_node(13, ty);
    let ptr_local = HirExpr::new(
        HirNodeId::new(14),
        sp(),
        HirType::HeapOwned(Box::new(HirType::User(ty))),
        HirExprKind::Local(LocalId::new(0)),
    );
    let assign = HirExpr::new(
        HirNodeId::new(15),
        sp(),
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Deref(Box::new(ptr_local)),
            value: Box::new(alloc),
        }),
    );
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Expression(assign), sp())],
        sp(),
    );
    let mut prog = make_program_with_body(body);
    analyse_then_promote(&mut prog);
    let stmt = &prog.functions[0].body.stmts[0];
    let HirStmtKind::Expression(e) = &stmt.kind else {
        panic!("expected Expression stmt");
    };
    let HirExprKind::Assign(a) = &e.kind else {
        panic!("expected Assign");
    };
    assert!(
        matches!(a.value.kind, HirExprKind::HeapAlloc(_)),
        "alloc assigned to Deref target must remain HeapAlloc; got {:?}",
        a.value.kind
    );
}

/// Sanity guard: assigning a `HeapAlloc` to a `Local` l-value
/// (`x = new T()`) is still tracked via `local_origins`, so the alloc
/// can still stack-promote when the local doesn't escape — the
/// non-Local guard in `visit_expr` is correct.
#[test]
fn assign_to_local_lvalue_does_not_force_heap() {
    use axle_common::Mutability;
    use axle_hir::{HirAssignExpr, HirLValue, HirVariableDecl, LocalId};

    let ty = TypeId::new(0);
    let alloc1 = heap_node(20, ty);
    let alloc2 = heap_node(21, ty);
    let decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "p".into(),
            ty: HirType::HeapOwned(Box::new(HirType::User(ty))),
            mutability: Mutability::Mutable,
            init: Some(alloc1),
        }),
        sp(),
    );
    let assign = HirExpr::new(
        HirNodeId::new(22),
        sp(),
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(0)),
            value: Box::new(alloc2),
        }),
    );
    let body = HirBlock::new(
        vec![decl, HirStmt::new(HirStmtKind::Expression(assign), sp())],
        sp(),
    );
    let mut prog = make_program_with_body(body);
    analyse_then_promote(&mut prog);
    // The local doesn't escape, so both allocs should promote to stack.
    let body = &prog.functions[0].body;
    let HirStmtKind::VariableDecl(v) = &body.stmts[0].kind else {
        panic!("expected VariableDecl");
    };
    let init = v.init.as_ref().expect("init");
    assert!(
        matches!(init.kind, HirExprKind::StackAlloc(_)),
        "decl init must promote to StackAlloc; got {:?}",
        init.kind
    );
    let HirStmtKind::Expression(e) = &body.stmts[1].kind else {
        panic!("expected Expression");
    };
    let HirExprKind::Assign(a) = &e.kind else {
        panic!("expected Assign");
    };
    assert!(
        matches!(a.value.kind, HirExprKind::StackAlloc(_)),
        "assign value to Local target must promote to StackAlloc; got {:?}",
        a.value.kind
    );
}

/// Reassignment-laundering escape: `let p = new T(); q = p; return q;`.
/// `local_origins` only maps `VariableDecl` inits, so it never learns
/// that `q` (declared separately) carries `p`'s allocation after the
/// reassignment. Returning `q` must still keep `p`'s `HeapAlloc` on the
/// heap — promoting it to the stack would return a pointer into the
/// freed frame (use-after-return). The `seal` reconciliation closes the
/// gap.
#[test]
fn reassign_laundered_heap_alloc_escapes() {
    use axle_common::Mutability;
    use axle_hir::{HirAssignExpr, HirLValue, HirVariableDecl, LocalId};

    let ty = TypeId::new(0);
    let p = LocalId::new(0);
    let q = LocalId::new(1);
    let owned_ty = HirType::HeapOwned(Box::new(HirType::User(ty)));
    // let p = new T();   (alloc node id 30)
    let decl_p = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: p,
            name: "p".into(),
            ty: owned_ty.clone(),
            mutability: Mutability::Mutable,
            init: Some(heap_node(30, ty)),
        }),
        sp(),
    );
    // let q = <something not p>;  (no heap origin — q starts unrelated)
    let decl_q = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: q,
            name: "q".into(),
            ty: owned_ty.clone(),
            mutability: Mutability::Mutable,
            init: None,
        }),
        sp(),
    );
    // q = p;
    let assign = HirExpr::new(
        HirNodeId::new(31),
        sp(),
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(q),
            value: Box::new(HirExpr::new(
                HirNodeId::new(32),
                sp(),
                owned_ty.clone(),
                HirExprKind::Local(p),
            )),
        }),
    );
    // return q;
    let ret = HirStmt::new(
        HirStmtKind::Return(Some(HirExpr::new(
            HirNodeId::new(33),
            sp(),
            owned_ty,
            HirExprKind::Local(q),
        ))),
        sp(),
    );
    let body = HirBlock::new(
        vec![
            decl_p,
            decl_q,
            HirStmt::new(HirStmtKind::Expression(assign), sp()),
            ret,
        ],
        sp(),
    );
    let mut prog = make_program_with_body(body);
    analyse_then_promote(&mut prog);
    let HirStmtKind::VariableDecl(v) = &prog.functions[0].body.stmts[0].kind else {
        panic!("expected VariableDecl for p");
    };
    let init = v.init.as_ref().expect("p init");
    assert!(
        matches!(init.kind, HirExprKind::HeapAlloc(_)),
        "alloc laundered through a reassignment and returned must stay HeapAlloc; got {:?}",
        init.kind
    );
}

/// Build `let c = new T(); let q = new T(); q = c.<field>; return q;` with the
/// projected field typed `field_ty`, and return the promoted program. The
/// container's alloc carries node id 50, the reassigned child's 51.
fn program_reassigning_a_projection(field_ty: HirType) -> HirProgram {
    use axle_common::Mutability;
    use axle_hir::{HirAssignExpr, HirFieldExpr, HirLValue, HirVariableDecl, LocalId};

    let ty = TypeId::new(0);
    let c = LocalId::new(0);
    let q = LocalId::new(1);
    let owned_ty = HirType::HeapOwned(Box::new(HirType::User(ty)));
    let decl_c = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: c,
            name: "c".into(),
            ty: owned_ty.clone(),
            mutability: Mutability::Mutable,
            init: Some(heap_node(50, ty)),
        }),
        sp(),
    );
    let decl_q = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: q,
            name: "q".into(),
            ty: field_ty.clone(),
            mutability: Mutability::Mutable,
            init: Some(heap_node(51, ty)),
        }),
        sp(),
    );
    // q = c.field;
    let projection = HirExpr::new(
        HirNodeId::new(52),
        sp(),
        field_ty.clone(),
        HirExprKind::Field(HirFieldExpr {
            receiver: Box::new(HirExpr::new(
                HirNodeId::new(53),
                sp(),
                owned_ty,
                HirExprKind::Local(c),
            )),
            index: 0,
            origin: ty,
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
        }),
    );
    let assign = HirExpr::new(
        HirNodeId::new(54),
        sp(),
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(q),
            value: Box::new(projection),
        }),
    );
    let ret = HirStmt::new(
        HirStmtKind::Return(Some(HirExpr::new(
            HirNodeId::new(55),
            sp(),
            field_ty,
            HirExprKind::Local(q),
        ))),
        sp(),
    );
    let body = HirBlock::new(
        vec![
            decl_c,
            decl_q,
            HirStmt::new(HirStmtKind::Expression(assign), sp()),
            ret,
        ],
        sp(),
    );
    let mut prog = make_program_with_body(body);
    analyse_then_promote(&mut prog);
    prog
}

fn container_init_kind(prog: &HirProgram) -> &HirExprKind {
    let HirStmtKind::VariableDecl(v) = &prog.functions[0].body.stmts[0].kind else {
        panic!("expected VariableDecl for c");
    };
    &v.init
        .as_ref()
        .expect("the fixture declares c with an initialiser")
        .kind
}

/// Reassignment from a projection: `let c = new T(); q = c.child; return q;`.
/// The three classifiers that decide whether a read carries a dangling
/// pointer — `mark_if_heap`, `OriginMap::resolve` and `reassign_source` —
/// must all peel a `Field` / `Index` read to its receiver. When the
/// reassignment one does not, the escape of `q` never reaches `c`, the
/// container is stack-promoted, and the returned pointer reads a popped
/// frame. The `let q = c.child` form is already covered by the origin map;
/// this pins the reassignment form to the same answer.
#[test]
fn test_reassign_source_field_projection_keeps_container_heap() {
    let ty = TypeId::new(0);
    let prog = program_reassigning_a_projection(HirType::HeapOwned(Box::new(HirType::User(ty))));
    assert!(
        matches!(container_init_kind(&prog), HirExprKind::HeapAlloc(_)),
        "a container whose child is reassigned out and returned must stay HeapAlloc; got {:?}",
        container_init_kind(&prog)
    );
}

/// The peel is gated on the projected value's type: a by-value scalar read
/// copies a value that cannot alias the container's storage, so
/// `q = c.count; return q;` leaves the container promotable. Holds the fix
/// above to a peel rather than a blanket escape of every reassignment RHS.
#[test]
fn test_reassign_source_scalar_projection_leaves_container_promotable() {
    let prog = program_reassigning_a_projection(HirType::I64);
    assert!(
        matches!(container_init_kind(&prog), HirExprKind::StackAlloc(_)),
        "a scalar projection reassigned out must not pin the container; got {:?}",
        container_init_kind(&prog)
    );
}

/// A `HeapAlloc` materialised in a `match` arm body and
/// returned through the match must stay heap-resident. The escape collector
/// must descend into `match` arms as it does into `if` / ternary — otherwise
/// the arm alloc is stack-promoted and the returned pointer dangles (UB).
#[test]
fn returned_heap_alloc_via_match_arm_stays_heap_alloc() {
    use axle_hir::pattern::HirPattern;
    use axle_hir::{HirMatch, HirMatchArm};

    let ty = TypeId::new(0);
    let scrutinee = HirExpr::new(
        HirNodeId::new(41),
        sp(),
        HirType::I32,
        HirExprKind::IntLiteral(0),
    );
    let m = HirExpr::new(
        HirNodeId::new(42),
        sp(),
        HirType::HeapOwned(Box::new(HirType::User(ty))),
        HirExprKind::Match(HirMatch {
            scrutinee: Box::new(scrutinee),
            arms: vec![HirMatchArm {
                pattern: HirPattern::Wildcard,
                guard: None,
                body: heap_node(40, ty),
                span: sp(),
            }],
        }),
    );
    let body = HirBlock::new(vec![HirStmt::new(HirStmtKind::Return(Some(m)), sp())], sp());
    let mut prog = make_program_with_body(body);
    analyse_then_promote(&mut prog);
    let HirStmtKind::Return(Some(e)) = &prog.functions[0].body.stmts[0].kind else {
        panic!("expected Return stmt");
    };
    let HirExprKind::Match(mm) = &e.kind else {
        panic!("expected Match");
    };
    assert!(
        matches!(mm.arms[0].body.kind, HirExprKind::HeapAlloc(_)),
        "alloc returned via a match arm must remain HeapAlloc; got {:?}",
        mm.arms[0].body.kind
    );
}

/// A `HeapAlloc` flowing out through the
/// right operand of a null-coalesce must stay heap-resident — the same blind
/// spot as the `match` arm, and the same unsound stack promotion if missed.
#[test]
fn returned_heap_alloc_via_null_coalesce_stays_heap_alloc() {
    use axle_hir::HirNullCoalesce;
    let ty = TypeId::new(0);
    let owned_ty = HirType::HeapOwned(Box::new(HirType::User(ty)));
    let lhs = HirExpr::new(
        HirNodeId::new(50),
        sp(),
        owned_ty.clone(),
        HirExprKind::NullLiteral,
    );
    let nc = HirExpr::new(
        HirNodeId::new(52),
        sp(),
        owned_ty,
        HirExprKind::NullCoalesce(HirNullCoalesce {
            lhs: Box::new(lhs),
            rhs: Box::new(heap_node(51, ty)),
            branchless: false,
        }),
    );
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Return(Some(nc)), sp())],
        sp(),
    );
    let mut prog = make_program_with_body(body);
    analyse_then_promote(&mut prog);
    let HirStmtKind::Return(Some(e)) = &prog.functions[0].body.stmts[0].kind else {
        panic!("expected Return stmt");
    };
    let HirExprKind::NullCoalesce(n) = &e.kind else {
        panic!("expected NullCoalesce");
    };
    assert!(
        matches!(n.rhs.kind, HirExprKind::HeapAlloc(_)),
        "alloc flowing out through `??` rhs must remain HeapAlloc; got {:?}",
        n.rhs.kind
    );
}

/// Builds `let prev : T; while (true) { let cur = new T(); <tail> }` and
/// returns the loop-body allocation's kind after the tier passes ran.
/// `tail` is appended inside the loop body, after `cur`'s declaration.
#[cfg(test)]
fn loop_body_alloc_kind_after_promotion(tail: Vec<HirStmt>) -> HirExprKind {
    use axle_common::Mutability;
    use axle_hir::{HirVariableDecl, HirWhileStmt, LocalId};

    let ty = TypeId::new(0);
    let owned_ty = HirType::HeapOwned(Box::new(HirType::User(ty)));
    let decl = |local, name: &str, init| {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local,
                name: name.into(),
                ty: owned_ty.clone(),
                mutability: Mutability::Mutable,
                init,
            }),
            sp(),
        )
    };
    // `prev` is declared OUTSIDE the loop: one slot the loop reuses.
    let decl_prev = decl(LocalId::new(0), "prev", None);
    // `cur` is declared INSIDE the loop: re-created every iteration.
    let mut body_stmts = vec![decl(LocalId::new(1), "cur", Some(heap_node(30, ty)))];
    body_stmts.extend(tail);
    let loop_stmt = HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: HirExpr::new(
                HirNodeId::new(29),
                sp(),
                HirType::Bool,
                HirExprKind::BoolLiteral(true),
            ),
            body: HirBlock::new(body_stmts, sp()),
            bounds_prechecks: vec![],
            meta: Default::default(),
        }),
        sp(),
    );
    let mut prog = make_program_with_body(HirBlock::new(vec![decl_prev, loop_stmt], sp()));
    analyse_then_promote(&mut prog);
    let HirStmtKind::While(w) = &prog.functions[0].body.stmts[1].kind else {
        panic!("expected the While statement");
    };
    let HirStmtKind::VariableDecl(v) = &w.body.stmts[0].kind else {
        panic!("expected VariableDecl for cur");
    };
    v.init.as_ref().expect("cur init").kind.clone()
}

/// A loop-local `new T()` reassigned into a local declared OUTSIDE the
/// loop (`prev = cur`) hands the object to the next iteration, so it must
/// not be stack-promoted: the whole loop shares ONE reused entry-block
/// alloca, and the next iteration's re-initialisation would be what the
/// reader observes through `prev` (a silently wrong value — an
/// accumulator loop reading 14 instead of 10).
#[test]
fn loop_reassign_to_outer_local_is_not_stack_promoted() {
    use axle_hir::{HirAssignExpr, HirLValue, LocalId};
    let owned_ty = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(0))));
    // prev = cur;
    let assign = HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            HirNodeId::new(31),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(HirExpr::new(
                    HirNodeId::new(32),
                    sp(),
                    owned_ty,
                    HirExprKind::Local(LocalId::new(1)),
                )),
            }),
        )),
        sp(),
    );
    let kind = loop_body_alloc_kind_after_promotion(vec![assign]);
    assert!(
        !matches!(kind, HirExprKind::StackAlloc(_)),
        "an alloc smuggled to an outer-scope local must not share one reused \
         per-iteration stack slot; got {kind:?}"
    );
}

/// `let prev = new T(); while (true) { prev = new T(); }`: the store outlives
/// its iteration so it stays off the stack, and the declaration value must
/// stay off it too — a reassigned local's release is planned from the
/// declaration's tier, and a stack value beside heap-tier stores is released
/// by no one.
#[test]
fn test_escape_loop_reassign_keeps_the_declaration_value_off_the_stack() {
    use axle_common::Mutability;
    use axle_hir::{HirAssignExpr, HirLValue, HirVariableDecl, HirWhileStmt, LocalId};

    let ty = TypeId::new(0);
    let owned_ty = HirType::HeapOwned(Box::new(HirType::User(ty)));
    let decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "prev".into(),
            ty: owned_ty.clone(),
            mutability: Mutability::Mutable,
            init: Some(heap_node(10, ty)),
        }),
        sp(),
    );
    let store = HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            HirNodeId::new(31),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(heap_node(40, ty)),
            }),
        )),
        sp(),
    );
    let loop_stmt = HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: HirExpr::new(
                HirNodeId::new(29),
                sp(),
                HirType::Bool,
                HirExprKind::BoolLiteral(true),
            ),
            body: HirBlock::new(vec![store], sp()),
            bounds_prechecks: vec![],
            meta: Default::default(),
        }),
        sp(),
    );
    let mut prog = make_program_with_body(HirBlock::new(vec![decl, loop_stmt], sp()));
    analyse_then_promote(&mut prog);
    let HirStmtKind::VariableDecl(v) = &prog.functions[0].body.stmts[0].kind else {
        panic!("expected the declaration of prev");
    };
    let declared = &v.init.as_ref().expect("prev init").kind;
    assert!(
        !matches!(declared, HirExprKind::StackAlloc(_)),
        "the declaration value shares a slot with heap-tier stores; got {declared:?}"
    );
}

/// The counterpart guard on the same shape: WITHOUT the outer-local
/// reassignment the allocation never leaves its iteration, so it must
/// still be stack-promoted. Pins the escape rule to the smuggling write
/// alone — marking every loop-body alloc escaped would cost the stack
/// tier across every loop in the language.
#[test]
fn loop_local_alloc_without_outer_reassign_still_promotes() {
    let kind = loop_body_alloc_kind_after_promotion(vec![]);
    assert!(
        matches!(kind, HirExprKind::StackAlloc(_)),
        "an alloc confined to its iteration must stay stack-promoted; got {kind:?}"
    );
}

/// The single-statement body's allocation kind after the tier passes ran.
fn single_stmt_alloc_kind(stmt: HirStmt, extract: fn(&HirStmt) -> &HirExpr) -> HirExprKind {
    let mut prog = make_program_with_body(HirBlock::new(vec![stmt], sp()));
    analyse_then_promote(&mut prog);
    extract(&prog.functions[0].body.stmts[0]).kind.clone()
}

/// A thrown allocation propagates out of the function exactly like a
/// returned one, so it must stay heap-resident. Promoting it would hand
/// the catch handler a pointer into the unwound frame.
#[test]
fn test_escape_thrown_heap_alloc_stays_heap_alloc() {
    let ty = TypeId::new(0);
    let throw = HirStmt::new(
        HirStmtKind::Throw(axle_hir::HirThrowStmt {
            value: heap_node(60, ty),
            thrown_class: Some(ty),
            value_owned: false,
            withheld: Vec::new(),
        }),
        sp(),
    );
    let kind = single_stmt_alloc_kind(throw, |s| {
        let HirStmtKind::Throw(t) = &s.kind else {
            panic!("expected Throw");
        };
        &t.value
    });
    assert!(
        matches!(kind, HirExprKind::HeapAlloc(_)),
        "a thrown alloc must remain HeapAlloc; got {kind:?}"
    );
}

/// An allocation moved into a struct field is owned by the aggregate and
/// outlives the expression, so it must not be stack-promoted — the
/// aggregate's teardown would free a stack pointer.
#[test]
fn test_escape_heap_alloc_in_struct_init_field_stays_heap_alloc() {
    let ty = TypeId::new(0);
    let init = HirExpr::new(
        HirNodeId::new(61),
        sp(),
        HirType::User(ty),
        HirExprKind::StructInit(axle_hir::HirStructInit {
            ty,
            fields: vec![axle_hir::HirFieldInit {
                index: 0,
                value: heap_node(62, ty),
                span: sp(),
            }],
            name_span: sp(),
        }),
    );
    let kind = single_stmt_alloc_kind(HirStmt::new(HirStmtKind::Expression(init), sp()), |s| {
        let HirStmtKind::Expression(e) = &s.kind else {
            panic!("expected Expression");
        };
        e
    });
    let HirExprKind::StructInit(si) = &kind else {
        panic!("expected StructInit; got {kind:?}");
    };
    assert!(
        matches!(si.fields[0].value.kind, HirExprKind::HeapAlloc(_)),
        "an alloc stored in a struct field must remain HeapAlloc; got {:?}",
        si.fields[0].value.kind
    );
}

/// An allocation moved into an enum payload is owned by the enum value and
/// freed by its teardown — same reasoning as a struct field.
#[test]
fn test_escape_heap_alloc_in_enum_payload_stays_heap_alloc() {
    let ty = TypeId::new(0);
    let ctor = HirExpr::new(
        HirNodeId::new(63),
        sp(),
        HirType::User(ty),
        HirExprKind::EnumCtor {
            enum_ty: ty,
            variant_index: 0,
            discriminant: 0,
            payload: vec![heap_node(64, ty)],
        },
    );
    let kind = single_stmt_alloc_kind(HirStmt::new(HirStmtKind::Expression(ctor), sp()), |s| {
        let HirStmtKind::Expression(e) = &s.kind else {
            panic!("expected Expression");
        };
        e
    });
    let HirExprKind::EnumCtor { payload, .. } = &kind else {
        panic!("expected EnumCtor; got {kind:?}");
    };
    assert!(
        matches!(payload[0].kind, HirExprKind::HeapAlloc(_)),
        "an alloc moved into an enum payload must remain HeapAlloc; got {:?}",
        payload[0].kind
    );
}

/// A `spawn`ed allocation crosses a task boundary and outlives the frame
/// that made it. Stack-promoting it would hand the worker thread a pointer
/// into a frame that returns immediately.
#[test]
fn test_escape_spawned_heap_alloc_stays_heap_alloc() {
    let ty = TypeId::new(0);
    let call = HirExpr::new(
        HirNodeId::new(65),
        sp(),
        HirType::Unit,
        HirExprKind::Call(axle_hir::HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(1)),
            args: vec![heap_node(66, ty)],
            callee_span: sp(),
            effect: Default::default(),
        }),
    );
    let spawn = HirExpr::new(
        HirNodeId::new(67),
        sp(),
        HirType::Future(Box::new(HirType::Unit)),
        HirExprKind::Spawn(HirSpawn::task(Box::new(call))),
    );
    let kind = single_stmt_alloc_kind(HirStmt::new(HirStmtKind::Expression(spawn), sp()), |s| {
        let HirStmtKind::Expression(e) = &s.kind else {
            panic!("expected Expression");
        };
        e
    });
    let HirExprKind::Spawn(spawn) = &kind else {
        panic!("expected Spawn; got {kind:?}");
    };
    let HirExprKind::Call(c) = &spawn.call.kind else {
        panic!("expected Call inside Spawn");
    };
    assert!(
        matches!(c.args[0].kind, HirExprKind::HeapAlloc(_)),
        "a spawned alloc must remain HeapAlloc; got {:?}",
        c.args[0].kind
    );
}

/// An allocation placed in an array literal is owned by the collection,
/// which can outlive the expression — it must stay on the heap.
#[test]
fn test_escape_heap_alloc_in_array_init_stays_heap_alloc() {
    let ty = TypeId::new(0);
    let arr = HirExpr::new(
        HirNodeId::new(68),
        sp(),
        HirType::Array {
            elem: Box::new(HirType::HeapOwned(Box::new(HirType::User(ty)))),
            size: ArraySize::Static(1),
        },
        HirExprKind::ArrayInit(vec![heap_node(69, ty)]),
    );
    let kind = single_stmt_alloc_kind(HirStmt::new(HirStmtKind::Expression(arr), sp()), |s| {
        let HirStmtKind::Expression(e) = &s.kind else {
            panic!("expected Expression");
        };
        e
    });
    let HirExprKind::ArrayInit(elems) = &kind else {
        panic!("expected ArrayInit; got {kind:?}");
    };
    assert!(
        matches!(elems[0].kind, HirExprKind::HeapAlloc(_)),
        "an alloc placed in an array must remain HeapAlloc; got {:?}",
        elems[0].kind
    );
}

/// The loop rule's third slot shape: writing the iteration's allocation into
/// a **parameter** hands it out of the frame just as an outer local does.
/// One reused per-iteration alloca behind a parameter the caller reads is the
/// same silently-wrong value.
#[test]
fn test_escape_loop_reassign_to_param_is_not_stack_promoted() {
    use axle_hir::{HirAssignExpr, HirLValue, LocalId, ParamId};
    let owned_ty = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(0))));
    let assign = HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            HirNodeId::new(70),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Param(ParamId::new(0)),
                value: Box::new(HirExpr::new(
                    HirNodeId::new(71),
                    sp(),
                    owned_ty,
                    HirExprKind::Local(LocalId::new(1)),
                )),
            }),
        )),
        sp(),
    );
    let kind = loop_body_alloc_kind_after_promotion(vec![assign]);
    assert!(
        !matches!(kind, HirExprKind::StackAlloc(_)),
        "an alloc smuggled into a parameter must not share one reused \
         per-iteration stack slot; got {kind:?}"
    );
}

/// The bounding counterpart: a write to a local declared INSIDE the same
/// loop body does not outlive the iteration, so the allocation still
/// promotes. Without this the rule could be widened to "any assignment in a
/// loop escapes" and every loop in the language would lose the stack tier
/// while all the negative tests above kept passing.
#[test]
fn test_escape_loop_reassign_to_loop_local_still_promotes() {
    use axle_common::Mutability;
    use axle_hir::{HirAssignExpr, HirLValue, HirVariableDecl, LocalId};

    let owned_ty = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(0))));
    // `let tmp;` declared inside the loop body, after `cur`.
    let decl_tmp = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(2),
            name: "tmp".into(),
            ty: owned_ty.clone(),
            mutability: Mutability::Mutable,
            init: None,
        }),
        sp(),
    );
    // tmp = cur;
    let assign = HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            HirNodeId::new(72),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(2)),
                value: Box::new(HirExpr::new(
                    HirNodeId::new(73),
                    sp(),
                    owned_ty,
                    HirExprKind::Local(LocalId::new(1)),
                )),
            }),
        )),
        sp(),
    );
    let kind = loop_body_alloc_kind_after_promotion(vec![decl_tmp, assign]);
    assert!(
        matches!(kind, HirExprKind::StackAlloc(_)),
        "an alloc written only to a same-iteration local must stay \
         stack-promoted; got {kind:?}"
    );
}

/// An `async` body is skipped wholesale: it suspends by returning, so a
/// stack-promoted value would die at every suspend while the frame lives on.
/// Even the most obviously frame-confined allocation must stay on the heap.
#[test]
fn test_escape_async_function_body_is_not_promoted() {
    let ty = TypeId::new(0);
    let mut prog = HirProgram::new();
    prog.push_function(HirFunction {
        kind: HirFunctionKind::Free,
        id: FunctionId::new(0),
        name: "f".into(),
        is_async: true,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(heap_node(74, ty)),
                sp(),
            )],
            sp(),
        ),
        span: sp(),
        ..Default::default()
    });
    analyse_then_promote(&mut prog);
    let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
        panic!("expected Expression stmt");
    };
    assert!(
        matches!(e.kind, HirExprKind::HeapAlloc(_)),
        "an async body's alloc must not be promoted; got {:?}",
        e.kind
    );
}

/// A `carried_body` (a body reconstructed from a precompiled generic stdlib
/// class) already had escape analysis run at stdlib build time, against the
/// un-promoted shape its drop statements were placed for. Re-promoting here
/// desyncs that cleanup — a free of a stack pointer.
#[test]
fn test_escape_carried_body_is_not_promoted() {
    let ty = TypeId::new(0);
    let mut prog = HirProgram::new();
    prog.push_function(HirFunction {
        kind: HirFunctionKind::Free,
        id: FunctionId::new(0),
        name: "f".into(),
        carried_body: true,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(heap_node(75, ty)),
                sp(),
            )],
            sp(),
        ),
        span: sp(),
        ..Default::default()
    });
    analyse_then_promote(&mut prog);
    let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
        panic!("expected Expression stmt");
    };
    assert!(
        matches!(e.kind, HirExprKind::HeapAlloc(_)),
        "a carried body's alloc must not be promoted; got {:?}",
        e.kind
    );
}
