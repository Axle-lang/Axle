//! The rules that read the callee, the exit value and the allocation kind:
//! a lent argument, a scalar or arena exit, a reassigned alias, a nested
//! loop's value reaching an outer place, and a dynamic array routed to the
//! arena. Each relaxed rule sits beside the control that must stay refused.

use std::collections::HashSet;

use axle_common::{DataInit, Mutability, OwnershipKind};
use axle_diagnostics::Span;
use axle_hir_core::ids::{ArenaId, FunctionId, HirNodeId, LocalId, ParamId, TypeId};
use axle_hir_core::positions::{FieldIndex, TraitMethodIndex};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{AccessBytes, ContainerMove, HirAllocStrategy, MachineForm};

use axle_hir::expr::{
    HirArenaAllocation, HirAssignExpr, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue,
    HirNewArray,
};
use axle_hir::program::{HirFunction, HirParameter, HirProgram};
use axle_hir::stmt::{
    HirBlock, HirForPattern, HirStmt, HirStmtKind, HirThrowStmt, HirVariableDecl, HirWhileStmt,
};

use super::origin::ArenaOrigins;
use super::*;

/// The arena-allocated object's local in every fixture.
const ARENA_LOCAL: u32 = 0;
/// A local declared before the loop.
const OUTER_LOCAL: u32 = 1;
/// A local declared in the body and bound to something that is not arena.
const BODY_ALIAS: u32 = 2;
/// The class every fixture allocates.
const OBJECT_CLASS: TypeId = TypeId::new(0);
/// The class of a callee's receiver that parks its argument.
const HOLDER_CLASS: TypeId = TypeId::new(2);
/// A function id no fixture declares.
const UNDECLARED_FUNCTION: FunctionId = FunctionId::new(99);

fn sp() -> Span {
    Span::new(0, 1)
}

fn expr(kind: HirExprKind, ty: HirType) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
}

fn object_ty() -> HirType {
    HirType::HeapOwned(Box::new(HirType::User(OBJECT_CLASS)))
}

/// An auto-promoted object: `ArenaAlloc` kind, still typed `HeapOwned<T>`.
fn arena_object() -> HirExpr {
    expr(
        HirExprKind::ArenaAlloc(HirArenaAllocation {
            ty: OBJECT_CLASS,
            args: vec![],
            arena: ArenaId::new(0),
            strategy: HirAllocStrategy::ArenaBump,
            unwind: Default::default(),
            finalizer: None,
            ctor_fid: None,
            ctor: Default::default(),
        }),
        object_ty(),
    )
}

fn array_ty() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I64),
        size: ArraySize::Dynamic,
    }
}

fn new_array(strategy: HirAllocStrategy) -> HirExpr {
    expr(
        HirExprKind::NewArray(HirNewArray {
            elem: HirType::I64,
            count: Box::new(expr(HirExprKind::IntLiteral(1), HirType::I64)),
            strategy,
            count_proof: Box::default(),
            data_init: DataInit::default(),
            supersedes: None,
            confinement: Default::default(),
        }),
        array_ty(),
    )
}

fn local(id: u32, ty: HirType) -> HirExpr {
    expr(HirExprKind::Local(LocalId::new(id)), ty)
}

fn decl(id: u32, ty: HirType, init: Option<HirExpr>) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(id),
            name: format!("l{id}"),
            ty,
            init,
            mutability: Mutability::Mutable,
        }),
        sp(),
    )
}

fn expr_stmt(e: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(e), sp())
}

fn assign_local(target: u32, value: HirExpr) -> HirStmt {
    expr_stmt(expr(
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(target)),
            value: Box::new(value),
        }),
        HirType::Unit,
    ))
}

/// A call of `target` on the arena local, whose value is typed `result`.
fn call_on_arena_local(target: HirCallTarget, result: HirType) -> HirStmt {
    expr_stmt(expr(
        HirExprKind::Call(HirCallExpr {
            target,
            args: vec![local(ARENA_LOCAL, object_ty())],
            callee_span: sp(),
            effect: Default::default(),
        }),
        result,
    ))
}

fn while_loop(stmts: Vec<HirStmt>) -> HirStmt {
    HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: expr(HirExprKind::BoolLiteral(true), HirType::Bool),
            body: HirBlock::new(stmts, sp()),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        sp(),
    )
}

fn object_param(id: u32, ownership: OwnershipKind) -> HirParameter {
    HirParameter {
        id: ParamId::new(id),
        name: format!("p{id}"),
        ty: object_ty(),
        ownership,
        span: sp(),
        ..Default::default()
    }
}

/// A free function taking the arena object as its only parameter.
fn callee(param: HirParameter) -> HirFunction {
    HirFunction {
        name: "callee".into(),
        params: vec![param],
        body: HirBlock::new(vec![], sp()),
        span: sp(),
        ..Default::default()
    }
}

/// The program: the function under test first, then `callees` in order, so
/// the first callee is `FunctionId(1)`. The flag returned is the one stamped
/// on the loop found at `loop_index` of the function's body.
fn per_iteration(body: Vec<HirStmt>, callees: Vec<HirFunction>, loop_index: usize) -> bool {
    let mut prog = HirProgram::new();
    prog.push_function(HirFunction {
        name: "f".into(),
        body: HirBlock::new(body, sp()),
        span: sp(),
        ..Default::default()
    });
    for c in callees {
        prog.push_function(c);
    }
    compute(&mut prog);
    match &prog.functions[0].body.stmts[loop_index].kind {
        HirStmtKind::While(w) => w.meta.arena_per_iteration,
        HirStmtKind::ForOf(fo) => fo.meta.arena_per_iteration,
        other => panic!("the fixture puts a loop at {loop_index}, found {other:?}"),
    }
}

/// `while (c) { let p = arena T(); callee(p); }` with the call typed `result`.
fn loop_calling(callees: Vec<HirFunction>, target: HirCallTarget, result: HirType) -> bool {
    let body = vec![while_loop(vec![
        decl(ARENA_LOCAL, object_ty(), Some(arena_object())),
        call_on_arena_local(target, result),
    ])];
    per_iteration(body, callees, 0)
}

fn first_callee() -> HirCallTarget {
    HirCallTarget::Function(FunctionId::new(1))
}

/// A borrowing callee that keeps nothing and returns `void` only lends: the
/// value is dead to it once the call returns, so the iteration's rewind
/// recycles nothing it still reads.
#[test]
fn test_arena_value_lent_to_a_borrowing_void_callee_qualifies() {
    let lender = callee(object_param(0, OwnershipKind::Borrowed));
    assert!(loop_calling(vec![lender], first_callee(), HirType::Unit));
}

/// A scalar-valued call lends just the same: a number names no storage.
#[test]
fn test_arena_value_lent_to_a_borrowing_scalar_callee_qualifies() {
    let lender = callee(object_param(0, OwnershipKind::Borrowed));
    assert!(loop_calling(vec![lender], first_callee(), HirType::I64));
}

/// The same callee, but the call's value is an object: it may be a view of
/// the argument (a getter), so the argument is not proven lent.
#[test]
fn test_arena_value_passed_to_a_callee_returning_an_object_disqualifies() {
    let lender = callee(object_param(0, OwnershipKind::Borrowed));
    assert!(!loop_calling(vec![lender], first_callee(), object_ty()));
}

/// An `own` parameter takes the value past the call.
#[test]
fn test_arena_value_passed_to_an_own_parameter_disqualifies() {
    let taker = callee(object_param(0, OwnershipKind::Owned));
    assert!(!loop_calling(vec![taker], first_callee(), HirType::Unit));
}

/// A machine callee moves every argument into its coroutine frame, whatever
/// the declared convention says: the frame outlives the iteration.
#[test]
fn test_arena_value_lent_to_a_machine_disqualifies() {
    let deferred = HirFunction {
        machine: MachineForm::Unlowered,
        ..callee(object_param(0, OwnershipKind::Borrowed))
    };
    assert!(!loop_calling(vec![deferred], first_callee(), HirType::Unit));
}

/// A position that moves its argument into a container the callee owns keeps
/// it, borrowed convention or not.
#[test]
fn test_arena_value_moved_into_a_container_disqualifies() {
    let pusher = callee(HirParameter {
        container_move: ContainerMove::Consumes,
        ..object_param(0, OwnershipKind::Borrowed)
    });
    assert!(!loop_calling(vec![pusher], first_callee(), HirType::Unit));
}

/// A borrowed parameter the body parks in a field of another object outlives
/// the call: the body, not the convention, says so.
#[test]
fn test_arena_value_parked_in_a_field_by_the_callee_disqualifies() {
    let holder_ty = HirType::HeapOwned(Box::new(HirType::User(HOLDER_CLASS)));
    let park = expr_stmt(expr(
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Field {
                receiver: Box::new(expr(HirExprKind::Param(ParamId::new(0)), holder_ty.clone())),
                index: FieldIndex::new(0),
                origin: HOLDER_CLASS,
                bytes: AccessBytes::default(),
            },
            value: Box::new(expr(HirExprKind::Param(ParamId::new(1)), object_ty())),
        }),
        HirType::Unit,
    ));
    let stasher = HirFunction {
        name: "stash".into(),
        params: vec![
            HirParameter {
                ty: holder_ty,
                ..object_param(0, OwnershipKind::Borrowed)
            },
            object_param(1, OwnershipKind::Borrowed),
        ],
        body: HirBlock::new(vec![park], sp()),
        span: sp(),
        ..Default::default()
    };
    let call = expr_stmt(expr(
        HirExprKind::Call(HirCallExpr {
            target: first_callee(),
            args: vec![
                expr(HirExprKind::NullLiteral, object_ty()),
                local(ARENA_LOCAL, object_ty()),
            ],
            callee_span: sp(),
            effect: Default::default(),
        }),
        HirType::Unit,
    ));
    let body = vec![while_loop(vec![
        decl(ARENA_LOCAL, object_ty(), Some(arena_object())),
        call,
    ])];
    assert!(!per_iteration(body, vec![stasher], 0));
}

/// A callee nothing declares is answered "keeps it".
#[test]
fn test_arena_value_passed_to_an_unresolved_callee_disqualifies() {
    let target = HirCallTarget::Function(UNDECLARED_FUNCTION);
    assert!(!loop_calling(vec![], target, HirType::Unit));
}

/// A trait slot whose declarers are not known whole keeps the argument:
/// an implementation nobody can see might park it.
#[test]
fn test_arena_value_passed_through_an_unknown_trait_slot_disqualifies() {
    let target = HirCallTarget::TraitMethod {
        trait_id: HOLDER_CLASS,
        method_index: TraitMethodIndex::new(0),
    };
    assert!(!loop_calling(vec![], target, HirType::Unit));
}

/// The shape of the known stack-slot bug: an object smuggled to an outer
/// local outlives its iteration. A lending call beside the store must not
/// make the store look safe.
#[test]
fn test_object_stored_into_an_outer_local_beside_a_lending_call_disqualifies() {
    let lender = callee(object_param(0, OwnershipKind::Borrowed));
    let body = vec![
        decl(OUTER_LOCAL, object_ty(), None),
        HirStmt::new(
            HirStmtKind::ForOf(axle_hir::stmt::HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(9)),
                iterable: expr(
                    HirExprKind::IntLiteral(0),
                    HirType::Range(Box::new(HirType::I64)),
                ),
                body: HirBlock::new(
                    vec![
                        decl(ARENA_LOCAL, object_ty(), Some(arena_object())),
                        call_on_arena_local(first_callee(), HirType::I64),
                        assign_local(OUTER_LOCAL, local(ARENA_LOCAL, object_ty())),
                    ],
                    sp(),
                ),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            sp(),
        ),
    ];
    assert!(!per_iteration(body, vec![lender], 1));
}

/// An arena value laundered through a body local that started as `null` is
/// still arena: `q = p; prev = q;` stores `p` in an outer local.
#[test]
fn test_arena_value_reassigned_through_a_body_local_then_stored_outside_disqualifies() {
    let body = vec![
        decl(OUTER_LOCAL, object_ty(), None),
        while_loop(vec![
            decl(ARENA_LOCAL, object_ty(), Some(arena_object())),
            decl(
                BODY_ALIAS,
                object_ty(),
                Some(expr(HirExprKind::NullLiteral, object_ty())),
            ),
            assign_local(BODY_ALIAS, local(ARENA_LOCAL, object_ty())),
            assign_local(OUTER_LOCAL, local(BODY_ALIAS, object_ty())),
        ]),
    ];
    assert!(!per_iteration(body, vec![], 1));
}

/// The reassigned alias handed to an `own` parameter is the arena value
/// handed to it.
#[test]
fn test_arena_value_reassigned_through_a_body_local_then_given_away_disqualifies() {
    let taker = callee(object_param(0, OwnershipKind::Owned));
    let give = expr_stmt(expr(
        HirExprKind::Call(HirCallExpr {
            target: first_callee(),
            args: vec![local(BODY_ALIAS, object_ty())],
            callee_span: sp(),
            effect: Default::default(),
        }),
        HirType::Unit,
    ));
    let body = vec![while_loop(vec![
        decl(ARENA_LOCAL, object_ty(), Some(arena_object())),
        decl(
            BODY_ALIAS,
            object_ty(),
            Some(expr(HirExprKind::NullLiteral, object_ty())),
        ),
        assign_local(BODY_ALIAS, local(ARENA_LOCAL, object_ty())),
        give,
    ])];
    assert!(!per_iteration(body, vec![taker], 0));
}

/// Returning the arena value carries it past every rewind.
#[test]
fn test_return_of_an_arena_value_disqualifies() {
    let body = vec![while_loop(vec![
        decl(ARENA_LOCAL, object_ty(), Some(arena_object())),
        HirStmt::new(
            HirStmtKind::Return(Some(local(ARENA_LOCAL, object_ty()))),
            sp(),
        ),
    ])];
    assert!(!per_iteration(body, vec![], 0));
}

/// Throwing the arena value hands it to a handler that outlives the frame.
#[test]
fn test_throw_of_an_arena_value_disqualifies() {
    let throw = HirStmt::new(
        HirStmtKind::Throw(HirThrowStmt {
            value: local(ARENA_LOCAL, object_ty()),
            thrown_class: None,
            value_owned: false,
            withheld: Vec::new(),
        }),
        sp(),
    );
    let body = vec![while_loop(vec![
        decl(ARENA_LOCAL, object_ty(), Some(arena_object())),
        throw,
    ])];
    assert!(!per_iteration(body, vec![], 0));
}

/// A number read out of an arena object is a copy: `return p.n` names none of
/// `p`'s storage.
#[test]
fn test_names_arena_storage_scalar_read_of_an_arena_base_is_not_arena() {
    let arena_locals = HashSet::from([LocalId::new(ARENA_LOCAL)]);
    let read = expr(
        HirExprKind::TupleAccess {
            base: Box::new(local(ARENA_LOCAL, object_ty())),
            index: FieldIndex::new(0),
        },
        HirType::I64,
    );
    assert!(!ArenaOrigins::holding(arena_locals).names_arena_storage(&read));
}

/// An inner loop's arena value stored in a local declared outside both loops
/// outlives the outer iteration too: neither loop may rewind.
#[test]
fn test_inner_arena_value_stored_outside_both_loops_disqualifies_both() {
    let inner = while_loop(vec![
        decl(ARENA_LOCAL, object_ty(), Some(arena_object())),
        assign_local(OUTER_LOCAL, local(ARENA_LOCAL, object_ty())),
    ]);
    let outer = while_loop(vec![inner]);
    let body = vec![decl(OUTER_LOCAL, object_ty(), None), outer];
    let mut prog = HirProgram::new();
    prog.push_function(HirFunction {
        name: "f".into(),
        body: HirBlock::new(body, sp()),
        span: sp(),
        ..Default::default()
    });
    compute(&mut prog);
    let HirStmtKind::While(outer) = &prog.functions[0].body.stmts[1].kind else {
        panic!("expected the outer While")
    };
    let HirStmtKind::While(inner) = &outer.body.stmts[0].kind else {
        panic!("expected the inner While")
    };
    assert!(!outer.meta.arena_per_iteration);
    assert!(!inner.meta.arena_per_iteration);
}

/// A `new T[n]` routed to the arena is arena storage: it qualifies the body
/// that only uses it locally.
#[test]
fn test_arena_array_bound_to_a_body_local_qualifies() {
    let body = vec![while_loop(vec![decl(
        ARENA_LOCAL,
        array_ty(),
        Some(new_array(HirAllocStrategy::ArenaBump)),
    )])];
    assert!(per_iteration(body, vec![], 0));
}

/// …and is gated like an arena object: stored outside, it disqualifies.
#[test]
fn test_arena_array_stored_into_an_outer_local_disqualifies() {
    let body = vec![
        decl(OUTER_LOCAL, array_ty(), None),
        while_loop(vec![
            decl(
                ARENA_LOCAL,
                array_ty(),
                Some(new_array(HirAllocStrategy::ArenaBump)),
            ),
            assign_local(OUTER_LOCAL, local(ARENA_LOCAL, array_ty())),
        ]),
    ];
    assert!(!per_iteration(body, vec![], 1));
}

/// A buffer on any other tier bumps nothing, so it gives the loop no scope.
#[test]
fn test_array_on_another_tier_does_not_qualify() {
    let body = vec![while_loop(vec![decl(
        ARENA_LOCAL,
        array_ty(),
        Some(new_array(HirAllocStrategy::LibcZeroed)),
    )])];
    assert!(!per_iteration(body, vec![], 0));
}
