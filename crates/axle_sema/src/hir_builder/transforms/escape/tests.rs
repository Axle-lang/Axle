//! Unit tests for escape analysis — covers `EscapeCollector`
//! marking rules + `StackPromoter` rewrite contract.

use super::promote_stack_allocations;
use axle_diagnostics::Span;
use axle_hir::{
    FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt,
    HirStmtKind, HirType, TypeId,
};

fn sp() -> Span {
    Span::dummy()
}

fn heap_node(id: u32, ty: TypeId) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(id),
        sp(),
        HirType::HeapOwned(Box::new(HirType::User(ty))),
        HirExprKind::HeapAlloc(axle_hir::HirAllocation { ty, args: vec![] }),
    )
}

fn make_program_with_body(body: HirBlock) -> HirProgram {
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
    promote_stack_allocations(&mut prog);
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
    promote_stack_allocations(&mut prog);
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
        }),
    );
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
        sp(),
    );
    let mut prog = make_program_with_body(body);
    promote_stack_allocations(&mut prog);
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
        }),
    );
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
        sp(),
    );
    let mut prog = make_program_with_body(body);
    // Push a callee `manhattan(p: Point)` with a Borrowed param.
    prog.push_function(HirFunction {
        kind: axle_hir::HirFunctionKind::Free,
        id: FunctionId::new(1),
        name: "manhattan".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: HirType::User(ty),
            ownership: OwnershipKind::Borrowed,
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

    promote_stack_allocations(&mut prog);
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
        }),
    );
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
        sp(),
    );
    let mut prog = make_program_with_body(body);
    prog.push_function(HirFunction {
        kind: axle_hir::HirFunctionKind::Free,
        id: FunctionId::new(1),
        name: "consume".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: HirType::User(ty),
            ownership: OwnershipKind::Owned,
            span: sp(),
            noalias: false,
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

    promote_stack_allocations(&mut prog);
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

/// BUG-3 regression: assigning a `HeapAlloc` through an `Index`
/// l-value (e.g. `obj.arr[i] = new T()`) must mark the alloc as
/// escaped. Before the fix, `EscapeCollector::visit_expr` only matched
/// `HirLValue::Field`, missing `Index`/`Deref` and silently
/// stack-promoting allocations whose lifetime escapes the frame.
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
            },
            value: Box::new(alloc),
        }),
    );
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Expression(assign), sp())],
        sp(),
    );
    let mut prog = make_program_with_body(body);
    promote_stack_allocations(&mut prog);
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

/// BUG-3 regression: assigning a `HeapAlloc` through a `Deref`
/// l-value (`*ptr = new T()`) must mark the alloc as escaped.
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
    promote_stack_allocations(&mut prog);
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
    promote_stack_allocations(&mut prog);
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
