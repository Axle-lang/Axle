//! Unit tests for escape analysis — covers `EscapeCollector`
//! marking rules + `StackPromoter` rewrite contract.

use super::promote_stack_allocations;
use axle_diagnostics::Span;
use axle_hir::{
    FunctionId, HirAllocation, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram,
    HirStmt, HirStmtKind, HirType, TypeId,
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

/// Audit P5 Tâche E: passing a `HeapAlloc` to a callee whose
/// param is `Borrowed` / `Mutable` must NOT mark it as
/// escaped — the callee can't outlive the call. Without this
/// fix, `manhattan(p: Point)` would force every `new Point(…)`
/// argument onto the heap.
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
        }],
        return_type: HirType::Unit,
        body: HirBlock::new(vec![], sp()),
        throws: vec![],
        is_async: false,
        is_native: false,
        locals: vec![],
        span: sp(),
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
        }],
        return_type: HirType::Unit,
        body: HirBlock::new(vec![], sp()),
        throws: vec![],
        is_async: false,
        is_native: false,
        locals: vec![],
        span: sp(),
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
