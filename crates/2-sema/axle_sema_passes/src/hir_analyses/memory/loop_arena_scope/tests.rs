//! The pass's tests: the qualification rule on hand-built bodies, and the
//! escape gates the checker must fire.

use std::collections::HashSet;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{ArenaId, FunctionId, HirNodeId, LocalId, TypeId};
use axle_hir_core::positions::{FieldIndex, VariantIndex};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{AccessBytes, HirAllocStrategy};

use axle_hir::expr::{HirArenaAllocation, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{
    HirBlock, HirForPattern, HirStmt, HirStmtKind, HirVariableDecl, HirWhileStmt,
};

use super::origin::ArenaOrigins;
use super::*;

fn sp() -> Span {
    Span::new(0, 1)
}

fn mk_expr(kind: HirExprKind, ty: HirType) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
}

fn mk_arena_alloc() -> HirExpr {
    mk_expr(
        HirExprKind::ArenaAlloc(HirArenaAllocation {
            ty: TypeId::new(0),
            args: vec![],
            arena: ArenaId::new(0),
            strategy: HirAllocStrategy::ArenaBump,
            unwind: Default::default(),
            finalizer: None,
            ctor_fid: None,
            ctor: Default::default(),
        }),
        HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
    )
}

fn make_fn(body: HirBlock) -> HirFunction {
    HirFunction {
        name: "f".into(),
        body,
        span: sp(),
        ..Default::default()
    }
}

/// Reading an element out of a tuple whose base is an arena local still
/// yields an arena value; classifying it as non-arena lets the ref slip
/// the `Assign` gate and outlive the per-iteration reset.
#[test]
fn test_names_arena_storage_tuple_access_of_an_arena_base_is_arena() {
    let mut arena_locals = HashSet::new();
    arena_locals.insert(LocalId::new(3));
    let base = mk_expr(HirExprKind::Local(LocalId::new(3)), HirType::Unit);
    let access = mk_expr(
        HirExprKind::TupleAccess {
            base: Box::new(base),
            index: FieldIndex::new(0),
        },
        HirType::Unit,
    );
    assert!(ArenaOrigins::holding(arena_locals).names_arena_storage(&access));
}

/// The same shape over a binding that is not arena-backed answers `false`
/// — the classifier keys on the origin set, not on the node spelling.
#[test]
fn test_names_arena_storage_tuple_access_of_a_plain_base_is_not_arena() {
    let base = mk_expr(HirExprKind::Local(LocalId::new(3)), HirType::Unit);
    let access = mk_expr(
        HirExprKind::TupleAccess {
            base: Box::new(base),
            index: FieldIndex::new(0),
        },
        HirType::Unit,
    );
    assert!(!ArenaOrigins::holding(HashSet::new()).names_arena_storage(&access));
}

#[test]
fn empty_loop_body_does_not_qualify() {
    let inner_body = HirBlock::new(vec![], sp());
    let while_stmt = HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
            body: inner_body,
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        sp(),
    );
    let body = HirBlock::new(vec![while_stmt], sp());
    let mut prog = HirProgram::new();
    prog.push_function(make_fn(body));
    compute(&mut prog);
    // No arena alloc inside → flag stays false.
    let kind = &prog.functions[0].body.stmts[0].kind;
    let HirStmtKind::While(w) = kind else {
        panic!("expected While")
    };
    assert!(!w.meta.arena_per_iteration);
}

#[test]
fn arena_alloc_bound_to_body_local_qualifies() {
    // `while (cond) { let p = arena T(); }` — `p` is declared
    // inside the body, no escape, qualifies.
    let decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "p".into(),
            ty: HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
            init: Some(mk_arena_alloc()),
            mutability: Mutability::Immutable,
        }),
        sp(),
    );
    let inner_body = HirBlock::new(vec![decl], sp());
    let while_stmt = HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
            body: inner_body,
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        sp(),
    );
    let body = HirBlock::new(vec![while_stmt], sp());
    let mut prog = HirProgram::new();
    prog.push_function(make_fn(body));
    compute(&mut prog);
    let HirStmtKind::While(w) = &prog.functions[0].body.stmts[0].kind else {
        panic!("expected While")
    };
    assert!(w.meta.arena_per_iteration);
}

/// Build `for i of <range> { <stmts> }` with the induction bound to
/// `LocalId(9)`. The iterable expression's exact shape is irrelevant
/// to this pass — only the body and the pattern are read.
fn mk_for_of(stmts: Vec<HirStmt>) -> HirStmt {
    HirStmt::new(
        HirStmtKind::ForOf(axle_hir::stmt::HirForOfStmt {
            pattern: HirForPattern::Identifier(LocalId::new(9)),
            iterable: mk_expr(
                HirExprKind::IntLiteral(0),
                HirType::Range(Box::new(HirType::I64)),
            ),
            body: HirBlock::new(stmts, sp()),
            bounds_prechecks: Vec::new(),
            has_outer_continue: false,
            meta: Default::default(),
        }),
        sp(),
    )
}

/// `for-of` lowers outside `HirLoopBuilder`, through its own range
/// engine, but honours the same per-iteration arena scope — so the
/// same qualification rule must stamp it.
#[test]
fn test_for_of_arena_alloc_bound_to_body_local_qualifies() {
    let decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "p".into(),
            ty: HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
            init: Some(mk_arena_alloc()),
            mutability: Mutability::Immutable,
        }),
        sp(),
    );
    let body = HirBlock::new(vec![mk_for_of(vec![decl])], sp());
    let mut prog = HirProgram::new();
    prog.push_function(make_fn(body));
    compute(&mut prog);
    let HirStmtKind::ForOf(fo) = &prog.functions[0].body.stmts[0].kind else {
        panic!("expected ForOf")
    };
    assert!(fo.meta.arena_per_iteration);
}

/// The escape rule is what keeps the per-iteration rewind from
/// freeing a value the next iteration (or the code after the loop)
/// still reads. Assigning the arena alloc to a local declared
/// OUTSIDE the body must disqualify the loop.
#[test]
fn test_for_of_arena_alloc_assigned_to_outer_local_disqualifies() {
    let outer_decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "last".into(),
            ty: HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
            init: None,
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    let smuggle = HirStmt::new(
        HirStmtKind::Expression(mk_expr(
            HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                target: axle_hir::expr::HirLValue::Local(LocalId::new(0)),
                value: Box::new(mk_arena_alloc()),
            }),
            HirType::Unit,
        )),
        sp(),
    );
    let body = HirBlock::new(vec![outer_decl, mk_for_of(vec![smuggle])], sp());
    let mut prog = HirProgram::new();
    prog.push_function(make_fn(body));
    compute(&mut prog);
    let HirStmtKind::ForOf(fo) = &prog.functions[0].body.stmts[1].kind else {
        panic!("expected ForOf")
    };
    assert!(
        !fo.meta.arena_per_iteration,
        "an arena value smuggled to an outer local outlives the iteration"
    );
}

/// Outer body holds a nested while whose body has an `ArenaAlloc`. The inner
/// loop's iterations all run inside one outer iteration, so its mark lies above
/// the outer's: whether or not it rewinds per iteration, the outer's rewind
/// reclaims what it leaves, and both loops qualify.
#[test]
fn test_nested_loop_with_arena_alloc_lets_both_loops_qualify() {
    let inner_decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(1),
            name: "q".into(),
            ty: HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
            init: Some(mk_arena_alloc()),
            mutability: Mutability::Immutable,
        }),
        sp(),
    );
    let inner_body = HirBlock::new(vec![inner_decl], sp());
    let inner_while = HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
            body: inner_body,
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        sp(),
    );
    let outer_decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "p".into(),
            ty: HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
            init: Some(mk_arena_alloc()),
            mutability: Mutability::Immutable,
        }),
        sp(),
    );
    let outer_body = HirBlock::new(vec![outer_decl, inner_while], sp());
    let outer_while = HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
            body: outer_body,
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        sp(),
    );
    let body = HirBlock::new(vec![outer_while], sp());
    let mut prog = HirProgram::new();
    prog.push_function(make_fn(body));
    compute(&mut prog);
    let HirStmtKind::While(w) = &prog.functions[0].body.stmts[0].kind else {
        panic!("expected While")
    };
    assert!(
        w.meta.arena_per_iteration,
        "an inner loop's arena storage dies within the outer iteration"
    );
    let HirStmtKind::While(inner) = &w.body.stmts[1].kind else {
        panic!("expected the nested While")
    };
    assert!(inner.meta.arena_per_iteration);
}

#[test]
fn arena_ref_embedded_in_struct_assigned_to_outer_disqualifies() {
    // `let outer; while (cond) { outer = Wrapper { f: arena T() }; }` — the arena ref
    // is smuggled into `outer` (declared outside the loop) inside a struct literal whose
    // own type is `User`, not `ArenaRef`. Mis-firing the per-iteration reset here would
    // leave `outer.f` dangling after the loop; the container guard must reject it.
    use axle_hir::expr::{HirAssignExpr, HirFieldInit, HirLValue, HirStructInit};
    let struct_init = mk_expr(
        HirExprKind::StructInit(HirStructInit {
            ty: TypeId::new(1),
            fields: vec![HirFieldInit {
                index: FieldIndex::new(0),
                value: mk_arena_alloc(),
                span: sp(),
            }],
            name_span: sp(),
        }),
        HirType::User(TypeId::new(1)),
    );
    let assign = HirStmt::new(
        HirStmtKind::Expression(mk_expr(
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(struct_init),
            }),
            HirType::Unit,
        )),
        sp(),
    );
    let inner_body = HirBlock::new(vec![assign], sp());
    let while_stmt = HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
            body: inner_body,
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        sp(),
    );
    // `outer` (LocalId 0) is declared BEFORE the loop, so it is an
    // outer local from the loop body's vantage point.
    let outer_decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "outer".into(),
            ty: HirType::User(TypeId::new(1)),
            init: None,
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    let body = HirBlock::new(vec![outer_decl, while_stmt], sp());
    let mut prog = HirProgram::new();
    prog.push_function(make_fn(body));
    compute(&mut prog);
    let HirStmtKind::While(w) = &prog.functions[0].body.stmts[1].kind else {
        panic!("expected While")
    };
    assert!(
        !w.meta.arena_per_iteration,
        "loop must not qualify when an arena ref is smuggled out via a struct literal"
    );
}

#[test]
fn arena_ref_embedded_in_enum_payload_assigned_to_outer_disqualifies() {
    // `let outer; while (cond) { outer = Some(arena T()); }` — the arena ref is smuggled
    // into `outer` inside an enum payload whose own type is the enum, not `ArenaRef`.
    // Without the `EnumCtor` container guard the loop is arena-promoted and `outer`'s
    // payload dangles after `axle_arena_reset_to_mark`; the guard must reject it.
    use axle_hir::expr::{HirAssignExpr, HirLValue};
    let enum_ctor = mk_expr(
        HirExprKind::EnumCtor {
            enum_ty: TypeId::new(1),
            variant_index: VariantIndex::new(0),
            discriminant: 0,
            payload: vec![mk_arena_alloc()],
        },
        HirType::User(TypeId::new(1)),
    );
    let assign = HirStmt::new(
        HirStmtKind::Expression(mk_expr(
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(enum_ctor),
            }),
            HirType::Unit,
        )),
        sp(),
    );
    let while_stmt = HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
            body: HirBlock::new(vec![assign], sp()),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        sp(),
    );
    let outer_decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "outer".into(),
            ty: HirType::User(TypeId::new(1)),
            init: None,
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    let body = HirBlock::new(vec![outer_decl, while_stmt], sp());
    let mut prog = HirProgram::new();
    prog.push_function(make_fn(body));
    compute(&mut prog);
    let HirStmtKind::While(w) = &prog.functions[0].body.stmts[1].kind else {
        panic!("expected While")
    };
    assert!(
        !w.meta.arena_per_iteration,
        "loop must not qualify when an arena ref is smuggled out via an enum payload"
    );
}

/// `while (cond) { let p = arena T(); return; }` — the return leaves through
/// the function's exit rewind, which reclaims the iteration's storage, and it
/// carries no value that could name `p`.
#[test]
fn test_return_without_a_value_in_body_qualifies() {
    let decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "p".into(),
            ty: HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
            init: Some(mk_arena_alloc()),
            mutability: Mutability::Immutable,
        }),
        sp(),
    );
    let ret = HirStmt::new(HirStmtKind::Return(None), sp());
    let inner_body = HirBlock::new(vec![decl, ret], sp());
    let while_stmt = HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
            body: inner_body,
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        sp(),
    );
    let body = HirBlock::new(vec![while_stmt], sp());
    let mut prog = HirProgram::new();
    prog.push_function(make_fn(body));
    compute(&mut prog);
    let HirStmtKind::While(w) = &prog.functions[0].body.stmts[0].kind else {
        panic!("expected While")
    };
    assert!(w.meta.arena_per_iteration);
}

#[test]
fn auto_promoted_arena_smuggled_to_outer_local_disqualifies() {
    // `let prev; while (cond) { let cur = <ArenaAlloc typed HeapOwned>; prev = cur; }`
    // — the alloc is AUTO-promoted, so its `kind` is `ArenaAlloc` but its `.ty` stays
    // `HeapOwned<T>`, never `ArenaRef`. A type-only gate would miss the smuggle past the
    // per-iteration reset and mis-qualify the loop → a UAF next iteration; the origin gate rejects.
    use axle_hir::expr::{HirAssignExpr, HirLValue};
    let heap_ty = HirType::HeapOwned(Box::new(HirType::Unit));
    let auto_alloc = mk_expr(
        HirExprKind::ArenaAlloc(HirArenaAllocation {
            ty: TypeId::new(0),
            args: vec![],
            arena: ArenaId::new(0),
            strategy: HirAllocStrategy::ArenaBump,
            unwind: Default::default(),
            finalizer: None,
            ctor_fid: None,
            ctor: Default::default(),
        }),
        heap_ty.clone(),
    );
    let cur_decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(1),
            name: "cur".into(),
            ty: heap_ty.clone(),
            init: Some(auto_alloc),
            mutability: Mutability::Immutable,
        }),
        sp(),
    );
    let assign = HirStmt::new(
        HirStmtKind::Expression(mk_expr(
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(mk_expr(
                    HirExprKind::Local(LocalId::new(1)),
                    heap_ty.clone(),
                )),
            }),
            HirType::Unit,
        )),
        sp(),
    );
    let while_stmt = HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
            body: HirBlock::new(vec![cur_decl, assign], sp()),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        sp(),
    );
    // `prev` (LocalId 0) is declared BEFORE the loop → an outer local.
    let prev_decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "prev".into(),
            ty: heap_ty,
            init: None,
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    let body = HirBlock::new(vec![prev_decl, while_stmt], sp());
    let mut prog = HirProgram::new();
    prog.push_function(make_fn(body));
    compute(&mut prog);
    let HirStmtKind::While(w) = &prog.functions[0].body.stmts[1].kind else {
        panic!("expected While")
    };
    assert!(
        !w.meta.arena_per_iteration,
        "an auto-promoted (HeapOwned-typed) arena alloc smuggled to an \
         outer local must disqualify the per-iteration reset (else UAF)"
    );
}

/// `while (cond) { let p = arena T(); f(p); }` where `f` declares no
/// parameter at that position — nothing proves the callee lends it, so it may
/// retain the pointer past the per-iteration `axle_arena_reset_to_mark`.
/// Exercises `Checker::visit_expr`'s `HirExprKind::Call` arm.
#[test]
fn test_arena_alloc_passed_as_call_arg_disqualifies() {
    use axle_hir::expr::{HirCallExpr, HirCallTarget};
    let decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "p".into(),
            ty: HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
            init: Some(mk_arena_alloc()),
            mutability: Mutability::Immutable,
        }),
        sp(),
    );
    let call = HirStmt::new(
        HirStmtKind::Expression(mk_expr(
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![mk_expr(
                    HirExprKind::Local(LocalId::new(0)),
                    HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
                )],
                callee_span: sp(),
                effect: Default::default(),
            }),
            HirType::Unit,
        )),
        sp(),
    );
    let inner_body = HirBlock::new(vec![decl, call], sp());
    let while_stmt = HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
            body: inner_body,
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        sp(),
    );
    let body = HirBlock::new(vec![while_stmt], sp());
    let mut prog = HirProgram::new();
    prog.push_function(make_fn(body));
    compute(&mut prog);
    let HirStmtKind::While(w) = &prog.functions[0].body.stmts[0].kind else {
        panic!("expected While")
    };
    assert!(
        !w.meta.arena_per_iteration,
        "an arena value passed as a call argument must disqualify the loop"
    );
}

/// `while (cond) { let p = arena T(); throw e; }` with `e` no arena value —
/// the unwind runs the function's exit rewind, as a throwing call already
/// does, so the thrown value is the only question and it names nothing here.
#[test]
fn test_throw_of_a_non_arena_value_qualifies() {
    let decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "p".into(),
            ty: HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
            init: Some(mk_arena_alloc()),
            mutability: Mutability::Immutable,
        }),
        sp(),
    );
    let throw = HirStmt::new(
        HirStmtKind::Throw(axle_hir::stmt::HirThrowStmt {
            value: mk_expr(HirExprKind::NullLiteral, HirType::Unit),
            thrown_class: None,
            value_owned: false,
            withheld: Vec::new(),
        }),
        sp(),
    );
    let inner_body = HirBlock::new(vec![decl, throw], sp());
    let while_stmt = HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
            body: inner_body,
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        sp(),
    );
    let body = HirBlock::new(vec![while_stmt], sp());
    let mut prog = HirProgram::new();
    prog.push_function(make_fn(body));
    compute(&mut prog);
    let HirStmtKind::While(w) = &prog.functions[0].body.stmts[0].kind else {
        panic!("expected While")
    };
    assert!(
        w.meta.arena_per_iteration,
        "a throw carrying no arena value leaves through the exit rewind"
    );
}

/// `while (cond) { let p = arena T(); outer.f = p; }` where `outer` is
/// declared OUTSIDE the loop — an assignment through a `Field` lvalue
/// (not a bare `Local`) is never provably safe (`safe_target` only
/// matches `HirLValue::Local`), so it must disqualify even though the
/// receiver object itself is a body-local's field on an outer value.
/// Exercises the `_ => false` arm of `Checker`'s `safe_target` match.
#[test]
fn test_arena_alloc_assigned_through_field_lvalue_disqualifies() {
    use axle_hir::expr::{HirAssignExpr, HirLValue};
    let outer_ty = HirType::User(TypeId::new(1));
    let outer_decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(0),
            name: "outer".into(),
            ty: outer_ty.clone(),
            init: None,
            mutability: Mutability::Mutable,
        }),
        sp(),
    );
    let p_decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(1),
            name: "p".into(),
            ty: HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
            init: Some(mk_arena_alloc()),
            mutability: Mutability::Immutable,
        }),
        sp(),
    );
    let field_assign = HirStmt::new(
        HirStmtKind::Expression(mk_expr(
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(mk_expr(HirExprKind::Local(LocalId::new(0)), outer_ty)),
                    index: FieldIndex::new(0),
                    origin: TypeId::new(1),
                    bytes: AccessBytes::default(),
                },
                value: Box::new(mk_expr(
                    HirExprKind::Local(LocalId::new(1)),
                    HirType::ArenaRef(Box::new(HirType::Unit), ArenaId::new(0)),
                )),
            }),
            HirType::Unit,
        )),
        sp(),
    );
    let inner_body = HirBlock::new(vec![p_decl, field_assign], sp());
    let while_stmt = HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: mk_expr(HirExprKind::BoolLiteral(true), HirType::Bool),
            body: inner_body,
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        sp(),
    );
    let body = HirBlock::new(vec![outer_decl, while_stmt], sp());
    let mut prog = HirProgram::new();
    prog.push_function(make_fn(body));
    compute(&mut prog);
    let HirStmtKind::While(w) = &prog.functions[0].body.stmts[1].kind else {
        panic!("expected While")
    };
    assert!(
        !w.meta.arena_per_iteration,
        "a Field-lvalue write of an arena value is never provably safe"
    );
}
