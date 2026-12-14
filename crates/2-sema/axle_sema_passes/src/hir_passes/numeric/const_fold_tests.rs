//! Unit tests of the constant-folding pass: the evaluator's refusals, the
//! substitution rules for locals and globals, the allocation verdict and the
//! scenarios that stress them together.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LambdaId, LocalId, ParamId};
use axle_hir_core::ops::{ArithOp, BitOp, CastKind, CompoundOp, IncDecOp, UnaryOp};
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::verdict::{HirFunctionKind, SlotClass};

use axle_hir::expr::{HirArithBinary, HirBitBinary, HirCastExpr, HirLValue, HirUnaryExpr};
use axle_hir::program::{HirGlobal, HirLambda};
use axle_hir::stmt::HirVariableDecl;

use super::*;

/// A folder driven directly by a test: no integer globals, and allocation
/// operands kept, so the walk answers for the expressions it is handed.
fn folder_with(lets: LetPropagation) -> ConstFolder {
    ConstFolder {
        froze_an_allocation: false,
        lets,
        allocations: AllocationOperands::Keep,
        written: HashSet::new(),
        constants: HashMap::new(),
        globals: HashMap::new(),
    }
}

fn lit(v: i128) -> HirExpr {
    lit_at(v, HirType::I32)
}

fn add(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    binop(ArithOp::Add, lhs, rhs)
}

fn cast_to(operand: HirExpr, to: HirType, kind: CastKind) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        to.clone(),
        HirExprKind::Cast(HirCastExpr {
            expr: Box::new(operand),
            to,
            kind,
            narrowing_fit: Default::default(),
            signedness: ScalarSignedness::default(),
        }),
    )
}

const EXACT_IN_F32: i128 = 1 << 24;

#[test]
fn a_constant_converted_to_a_float_becomes_the_float_constant() {
    for (operand, to, expected) in [
        (lit(3), HirType::F32, 3.0),
        (lit(3), HirType::F64, 3.0),
        (lit(-EXACT_IN_F32), HirType::F32, -(EXACT_IN_F32 as f64)),
    ] {
        let mut e = cast_to(operand, to.clone(), CastKind::IntToFloat);
        folder_with(LetPropagation::ConstOnly).visit_expr(&mut e);

        assert_eq!(e.ty, to);
        assert!(matches!(e.kind, HirExprKind::FloatLiteral(v) if v == expected));
    }
}

#[test]
fn a_float_constant_narrowed_to_f32_is_rounded_once() {
    let operand = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::F64,
        HirExprKind::FloatLiteral(0.1),
    );
    let mut e = cast_to(operand, HirType::F32, CastKind::FloatTruncation);
    folder_with(LetPropagation::ConstOnly).visit_expr(&mut e);

    assert!(matches!(e.kind, HirExprKind::FloatLiteral(v) if v == f64::from(0.1_f32)));
}

#[test]
fn an_integer_f32_cannot_hold_exactly_keeps_its_conversion() {
    let mut e = cast_to(lit(EXACT_IN_F32 + 1), HirType::F32, CastKind::IntToFloat);
    folder_with(LetPropagation::ConstOnly).visit_expr(&mut e);

    assert!(matches!(e.kind, HirExprKind::Cast(_)));
}

#[test]
fn a_conversion_of_a_value_that_is_not_a_constant_stays() {
    let value = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(axle_hir_core::ids::ParamId::new(0)),
    );
    let mut e = cast_to(value, HirType::F32, CastKind::IntToFloat);
    folder_with(LetPropagation::ConstOnly).visit_expr(&mut e);

    assert!(matches!(e.kind, HirExprKind::Cast(_)));
}

#[test]
fn literal_arith_collapses() {
    let mut e = add(lit(2), lit(3));
    try_fold_in_place(&mut e);
    assert!(matches!(e.kind, HirExprKind::IntLiteral(5)));
}

#[test]
fn nested_literal_arith_collapses() {
    // (2 + 3) + 4 → walk_mut folds (2+3) → 5, then 5+4 → 9.
    let mut e = add(add(lit(2), lit(3)), lit(4));
    folder_with(LetPropagation::ConstOnly).visit_expr(&mut e);
    assert!(matches!(e.kind, HirExprKind::IntLiteral(9)));
}

#[test]
fn overflow_skips_fold() {
    // i8::MAX + 1 = 128 doesn't fit i8 — leave the tree alone.
    let mut e = arith_at(
        ArithOp::Add,
        lit_at(ONE_TWENTY_SEVEN, HirType::I8),
        lit_at(1, HirType::I8),
        HirType::I8,
    );
    try_fold_in_place(&mut e);
    assert!(matches!(e.kind, HirExprKind::ArithBinary(_)));
}

fn binop(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    arith_at(op, lhs, rhs, HirType::I32)
}

#[test]
fn intermediate_overflow_skips_fold() {
    // `(100000 * 100000) / 100000 : i32`. The final quotient (100000)
    // fits i32, but the product overflows i32 and wraps at runtime, so
    // the tree must be left intact — folding to 100000 would diverge
    // from the running program's 14100.
    let inner = binop(ArithOp::Mul, lit(100_000), lit(100_000));
    let mut e = binop(ArithOp::Div, inner, lit(100_000));
    try_fold_in_place(&mut e);
    assert!(matches!(e.kind, HirExprKind::ArithBinary(_)));
}

#[test]
fn already_a_literal_is_left_alone() {
    let mut e = lit(42);
    try_fold_in_place(&mut e);
    assert!(matches!(e.kind, HirExprKind::IntLiteral(42)));
}

/// `const K : i32 = 2 * 8;` — a const-foldable arithmetic init (not a
/// bare literal) records its evaluated value so later `Local(K)`
/// references can fold to `16`.
#[test]
fn record_const_binding_accepts_foldable_arith_init() {
    let stmt = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(3),
            name: "K".into(),
            ty: HirType::I32,
            init: Some(binop(ArithOp::Mul, lit(2), lit(8))),
            mutability: Mutability::Immutable,
        }),
        Span::dummy(),
    );
    let mut map = HashMap::new();
    let unwritten = HashSet::new();
    record_const_local_binding(&stmt, &unwritten, &mut map);
    assert_eq!(map.get(&LocalId::new(3)), Some(&16));
}

/// A foldable init whose value overflows the binding's declared type is
/// NOT recorded — `const K : i8 = 100 + 100` (200) would miscompile any
/// `Local(K)` substitution, so the fits-gate refuses it.
#[test]
fn record_const_binding_rejects_out_of_range_init() {
    let i8_lit = |v: i128| {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I8,
            HirExprKind::IntLiteral(v),
        )
    };
    let init = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I8,
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Add,
            lhs: Box::new(i8_lit(100)),
            rhs: Box::new(i8_lit(100)),
            unified_ty: HirType::I8,
            exactness: Default::default(),
        }),
    );
    let stmt = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(5),
            name: "K".into(),
            ty: HirType::I8,
            init: Some(init),
            mutability: Mutability::Immutable,
        }),
        Span::dummy(),
    );
    let mut map = HashMap::new();
    record_const_local_binding(&stmt, &HashSet::new(), &mut map);
    assert!(
        !map.contains_key(&LocalId::new(5)),
        "out-of-range const must not record"
    );
}

#[test]
fn const_local_reference_substitutes_to_literal() {
    // const N = 21; let x = N + 14;
    // After fold, the body's `Local(N) + 14` should collapse to
    // `IntLiteral(35)`.
    use axle_hir::program::HirLocal;
    let n_id = LocalId::new(0);
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: n_id,
                name: "N".into(),
                ty: HirType::I32,
                init: Some(lit(21)),
                mutability: Mutability::Immutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Return(Some(add(
                HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Local(n_id),
                ),
                lit(14),
            ))),
            Span::dummy(),
        ),
    ];
    let body = axle_hir::stmt::HirBlock::new(stmts, Span::dummy());
    let mut f = axle_hir::program::HirFunction {
        kind: HirFunctionKind::Free,
        id: FunctionId::new(0),
        name: "f".into(),
        return_type: HirType::I32,
        body,
        locals: vec![HirLocal {
            id: n_id,
            name: "N".into(),
            ty: HirType::I32,
            span: Span::dummy(),
            slot_class: SlotClass::default(),
            owns_ffi_string: false,
            static_buf_count: None,
            load_nonnull: false,
            ..Default::default()
        }],
        span: Span::dummy(),
        ..Default::default()
    };
    let mut folder = folder_with(LetPropagation::Substitute);
    folder.visit_function(&mut f);
    let HirStmtKind::Return(Some(ret_expr)) = &f.body.stmts[1].kind else {
        panic!("expected return");
    };
    assert!(
        matches!(ret_expr.kind, HirExprKind::IntLiteral(35)),
        "expected IntLiteral(35), got {:?}",
        ret_expr.kind
    );
}

/// `let x = 16;` in a block, plus whatever extra statements `more` adds.
fn block(more: Vec<HirStmt>) -> axle_hir::stmt::HirBlock {
    let mut stmts = vec![HirStmt::new(
        HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
            local: axle_hir_core::ids::LocalId::new(0),
            name: "w".into(),
            ty: HirType::I64,
            init: Some(lit(16)),
            mutability: Mutability::Mutable,
        }),
        Span::dummy(),
    )];
    stmts.extend(more);
    axle_hir::stmt::HirBlock::new(stmts, Span::dummy())
}

fn local_expr(id: u32) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::Local(axle_hir_core::ids::LocalId::new(id)),
    )
}

fn stmt_of(e: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
}

fn assign_to(id: u32) -> HirStmt {
    stmt_of(HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
            target: HirLValue::Local(axle_hir_core::ids::LocalId::new(id)),
            value: Box::new(lit(8)),
        }),
    ))
}

#[test]
fn test_binding_writes_is_empty_for_a_binding_nothing_touches() {
    // The admitting case: a `let` read but never written is exactly as
    // constant as a declared `const`, and must be propagated like one.
    assert!(block(vec![stmt_of(local_expr(0))])
        .binding_writes()
        .locals
        .is_empty());
}

#[test]
fn test_binding_writes_catches_a_plain_reassignment() {
    assert!(block(vec![assign_to(0)])
        .binding_writes()
        .locals
        .contains(&LocalId::new(0)));
}

#[test]
fn test_binding_writes_catches_a_write_nested_under_an_expression() {
    // The write is buried in a call argument, so a scan that only looked at
    // statement tails would miss it — descent is the visitor's for exactly
    // this reason.
    let nested = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::Block(Box::new(axle_hir::stmt::HirBlock::new(
            vec![assign_to(0)],
            Span::dummy(),
        ))),
    );
    assert!(block(vec![stmt_of(nested)])
        .binding_writes()
        .locals
        .contains(&LocalId::new(0)));
}

#[test]
fn test_binding_writes_catches_inc_dec_and_compound() {
    let inc = stmt_of(HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::IncDec(axle_hir::expr::HirIncDecExpr {
            exactness: Default::default(),
            target: HirLValue::Local(axle_hir_core::ids::LocalId::new(0)),
            op: IncDecOp::PostInc,
        }),
    ));
    assert!(block(vec![inc])
        .binding_writes()
        .locals
        .contains(&LocalId::new(0)));

    let compound = stmt_of(HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::Compound(axle_hir::expr::HirCompoundExpr {
            exactness: Default::default(),
            target: HirLValue::Local(axle_hir_core::ids::LocalId::new(0)),
            op: CompoundOp::Arith(ArithOp::Add),
            value: Box::new(lit(1)),
        }),
    ));
    assert!(block(vec![compound])
        .binding_writes()
        .locals
        .contains(&LocalId::new(0)));
}

#[test]
fn test_binding_writes_catches_an_address_taken_binding() {
    // `&w` hands the address out; anything may write through it, so the
    // binding is no longer knowably constant even with no visible store.
    let addr = stmt_of(HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::AddrOf(Box::new(local_expr(0))),
    ));
    assert!(block(vec![addr])
        .binding_writes()
        .locals
        .contains(&LocalId::new(0)));
}

#[test]
fn test_record_const_local_binding_admits_a_let_only_when_unwritten() {
    // The gate itself, both ways round. A `let` is recorded when the scan
    // says the body never writes it, and refused when it does — refusing is
    // what keeps a written binding from being replaced by a value the
    // running program may not hold.
    let decl = block(vec![]).stmts.remove(0);
    let unwritten: HashSet<LocalId> = HashSet::new();
    let mut out = HashMap::new();
    record_const_local_binding(&decl, &unwritten, &mut out);
    assert_eq!(out.get(&LocalId::new(0)), Some(&16));

    let written: HashSet<LocalId> = HashSet::from([LocalId::new(0)]);
    let mut out = HashMap::new();
    record_const_local_binding(&decl, &written, &mut out);
    assert!(out.is_empty());
}

/// With propagation off the editor keeps every name: the folder records no
/// binding at all, whatever the body writes.
#[test]
fn test_const_only_records_no_binding() {
    let mut decl = block(vec![]).stmts.remove(0);
    let mut folder = folder_with(LetPropagation::ConstOnly);
    folder.visit_stmt(&mut decl);

    assert!(folder.constants.is_empty());
}

/// An `ArrayRepeat` whose count is a foldable tree, wrapped in a function so
/// `fold_program` reaches it the way it reaches real code.
fn program_with_array_repeat(count: HirExpr) -> HirProgram {
    program_with_array_repeat_of(lit(0), count)
}

/// The same, with the element value the repeat fills with spelled out.
fn program_with_array_repeat_of(value: HirExpr, count: HirExpr) -> HirProgram {
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::HirBlock;
    let repeat = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::ArrayRepeat {
            value: Box::new(value),
            count: Box::new(count),
            uninit_ok: false,
            strategy: Default::default(),
            fill_byte: None,
            headered: false,
            count_proof: Default::default(),
            data_init: Default::default(),
        },
    );
    let mut program = HirProgram::new();
    program.push_function(HirFunction {
        name: "f".into(),
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(repeat), Span::dummy())],
            Span::dummy(),
        ),
        ..Default::default()
    });
    program
}

/// Freezing an allocation's count is the one fold that arms this pass's
/// invalidation, so it is the one that must answer `Yes`.
#[test]
fn test_folding_an_allocation_count_reports_changed() {
    let mut program = program_with_array_repeat(add(lit(2), lit(4)));
    assert_eq!(
        fold_program(
            &mut program,
            LetPropagation::ConstOnly,
            AllocationOperands::Fold
        ),
        Changed::Yes
    );
}

/// The run after the drop plan is drawn keeps the count a tier reads, and
/// reports no change, so the plan it was drawn against stays true.
#[test]
fn test_keep_allocations_leaves_an_allocation_count_standing() {
    let mut program = program_with_array_repeat(add(lit(2), lit(4)));
    assert_eq!(
        fold_program(
            &mut program,
            LetPropagation::ConstOnly,
            AllocationOperands::Keep
        ),
        Changed::No
    );
    let HirStmtKind::Expression(repeat) = &program.functions[0].body.stmts[0].kind else {
        panic!("the body is the one allocation statement");
    };
    let HirExprKind::ArrayRepeat { count, .. } = &repeat.kind else {
        panic!("the statement is an array repeat");
    };
    assert!(
        count.as_int_literal().is_none(),
        "a kept allocation count must not be frozen: {:?}",
        count.kind
    );
}

/// A count that was already a literal is not a transition: `alloc_routing`
/// reads exactly what it would have read without this pass. Reporting `Yes`
/// here would clear the drop plan on every program holding a fixed-size
/// array, which is most of them — the false report that would make the
/// guard useless.
#[test]
fn test_an_already_constant_count_reports_unchanged() {
    let mut program = program_with_array_repeat(lit(8));
    assert_eq!(
        fold_program(
            &mut program,
            LetPropagation::ConstOnly,
            AllocationOperands::Fold
        ),
        Changed::No
    );
}

/// And a fold with no allocation in sight reports unchanged, however much it
/// rewrote. `Changed` here means "the fact I declared is now stale", not
/// "I did something".
#[test]
fn test_folding_ordinary_arithmetic_reports_unchanged() {
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::HirBlock;
    let mut program = HirProgram::new();
    program.push_function(HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(add(lit(2), lit(3)))),
                Span::dummy(),
            )],
            Span::dummy(),
        ),
        ..Default::default()
    });
    assert_eq!(
        fold_program(
            &mut program,
            LetPropagation::ConstOnly,
            AllocationOperands::Fold
        ),
        Changed::No
    );
    // The fold still happened — otherwise the assertion above would hold for
    // a pass that did nothing at all.
    let HirStmtKind::Return(Some(ret)) = &program.functions[0].body.stmts[0].kind else {
        panic!("expected a return");
    };
    assert_eq!(ret.as_int_literal(), Some(5));
}

/// A program whose body is `let w = 16;` followed by an expression that
/// reads `w` — the shape the two propagation modes answer differently.
fn program_reading_an_unwritten_let() -> HirProgram {
    let mut program = HirProgram::new();
    program.push_function(HirFunction {
        id: FunctionId::new(0),
        name: "f".into(),
        kind: HirFunctionKind::Free,
        body: block(vec![stmt_of(local_expr(0))]),
        span: Span::dummy(),
        ..Default::default()
    });
    program
}

/// The statement the folder leaves behind for `w`, as it now reads.
fn tail_of(program: &HirProgram) -> &HirExprKind {
    let HirStmtKind::Expression(e) = &program.functions[0].body.stmts[1].kind else {
        panic!("the second statement is the read of `w`");
    };
    &e.kind
}

/// `Substitute` stands a provably-unwritten `let` in for its literal: the
/// two spellings mean the same constant, so they must compile to the same
/// facts.
#[test]
fn test_let_propagation_substitute_replaces_an_unwritten_binding() {
    let mut program = program_reading_an_unwritten_let();
    let _ = fold_program(
        &mut program,
        LetPropagation::Substitute,
        AllocationOperands::Fold,
    );
    assert!(
        matches!(tail_of(&program), HirExprKind::IntLiteral(16)),
        "an unwritten `let` is as constant as a declared `const`: {:?}",
        tail_of(&program)
    );
}

/// `ConstOnly` leaves the identifier standing. That is the editor's trade,
/// not a weaker fold: a `let` replaced by its literal is a name the span
/// index no longer holds, so hover and go-to-definition on it resolve to
/// nothing.
#[test]
fn test_let_propagation_const_only_leaves_the_identifier_standing() {
    let mut program = program_reading_an_unwritten_let();
    let _ = fold_program(
        &mut program,
        LetPropagation::ConstOnly,
        AllocationOperands::Fold,
    );
    assert!(
        matches!(tail_of(&program), HirExprKind::Local(_)),
        "the editor path must still see the name the user wrote: {:?}",
        tail_of(&program)
    );
}

/// The default rewrites less rather than more, so a caller that has not
/// thought about which half of the language it is answering for does not
/// silently take the name away from the editor.
#[test]
fn test_let_propagation_defaults_to_const_only() {
    assert_eq!(LetPropagation::default(), LetPropagation::ConstOnly);
}

/// Neither mode touches a binding the body writes — the soundness half,
/// and the one that is the same answer under both.
#[test]
fn test_no_let_propagation_mode_substitutes_a_written_binding() {
    for mode in [LetPropagation::Substitute, LetPropagation::ConstOnly] {
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            body: block(vec![assign_to(0), stmt_of(local_expr(0))]),
            span: Span::dummy(),
            ..Default::default()
        });
        let _ = fold_program(&mut program, mode, AllocationOperands::Fold);
        let HirStmtKind::Expression(e) = &program.functions[0].body.stmts[2].kind else {
            panic!("the third statement is the read of `w`");
        };
        assert!(
            matches!(e.kind, HirExprKind::Local(_)),
            "{mode:?} substituted a binding the body reassigns: {:?}",
            e.kind
        );
    }
}

/// A body whose one statement reads global `0`, typed `ty`, declared with
/// `init`.
fn program_reading_a_global(ty: HirType, init: axle_hir::program::HirConstValue) -> HirProgram {
    let mut program = HirProgram::new();
    program.globals.push(HirGlobal {
        id: axle_hir_core::ids::GlobalId::new(0),
        name: "N".into(),
        ty: ty.clone(),
        init,
        span: Span::dummy(),
    });
    let read = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        ty,
        HirExprKind::Global(axle_hir_core::ids::GlobalId::new(0)),
    );
    program.push_function(HirFunction {
        id: FunctionId::new(0),
        name: "f".into(),
        kind: HirFunctionKind::Free,
        body: axle_hir::stmt::HirBlock::new(vec![stmt_of(read)], Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    });
    program
}

fn only_expr(program: &HirProgram) -> &HirExprKind {
    let HirStmtKind::Expression(e) = &program.functions[0].body.stmts[0].kind else {
        panic!("the only statement is the global read");
    };
    &e.kind
}

#[test]
fn test_substitute_integer_global_becomes_its_literal() {
    let mut program =
        program_reading_a_global(HirType::I32, axle_hir::program::HirConstValue::Int(64));
    let _ = fold_program(
        &mut program,
        LetPropagation::Substitute,
        AllocationOperands::Fold,
    );
    assert!(matches!(only_expr(&program), HirExprKind::IntLiteral(64)));
}

/// The editor keeps the name, as it does for a `let`.
#[test]
fn test_const_only_leaves_a_global_read_standing() {
    let mut program =
        program_reading_a_global(HirType::I32, axle_hir::program::HirConstValue::Int(64));
    let _ = fold_program(
        &mut program,
        LetPropagation::ConstOnly,
        AllocationOperands::Fold,
    );
    assert!(matches!(only_expr(&program), HirExprKind::Global(_)));
}

#[test]
fn test_substitute_non_integer_global_is_left_standing() {
    let mut program =
        program_reading_a_global(HirType::F64, axle_hir::program::HirConstValue::Float(1.5));
    let _ = fold_program(
        &mut program,
        LetPropagation::Substitute,
        AllocationOperands::Fold,
    );
    assert!(matches!(only_expr(&program), HirExprKind::Global(_)));
}

const NEG_ONE: i128 = -1;
const FOUR: i128 = 4;
const FIVE: i128 = 5;
const SEVEN: i128 = 7;
const EIGHT: i128 = 8;
const SIXTEEN: i128 = 16;
const SIXTY_FOUR: i128 = 64;
const ONE_HUNDRED: i128 = 100;
const ONE_TWENTY_SEVEN: i128 = 127;
const TWENTY_SEVEN: i128 = 27;
const TWO_HUNDRED: i128 = 200;
const SHIFT_PAST_I32: i128 = 32;
const SHIFT_INTO_SIGN_I32: i128 = 31;
const SHIFT_INTO_SIGN_I64: i128 = 63;
const I8_MIN: i128 = -128;
const I32_MIN: i128 = i32::MIN as i128;
const I32_MAX: i128 = i32::MAX as i128;
const I64_MIN: i128 = i64::MIN as i128;

/// An integer literal carried at `ty`, so a fold's result is judged against
/// the width the program computes in.
fn lit_at(value: i128, ty: HirType) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        ty,
        HirExprKind::IntLiteral(value),
    )
}

/// `lhs op rhs` computed and typed at `ty`.
fn arith_at(op: ArithOp, lhs: HirExpr, rhs: HirExpr, ty: HirType) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        ty.clone(),
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: ty,
            exactness: Default::default(),
        }),
    )
}

/// `lhs op rhs` on a bit or shift operator, typed at `ty`.
fn bit_at(op: BitOp, lhs: HirExpr, rhs: HirExpr, ty: HirType) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        ty,
        HirExprKind::BitBinary(HirBitBinary {
            signedness: ScalarSignedness::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        }),
    )
}

/// The kind `e` holds after one in-place fold attempt.
fn fold_once(mut e: HirExpr) -> HirExprKind {
    try_fold_in_place(&mut e);
    e.kind
}

/// `i32::MIN / -1` has no `i32` quotient; the division must stay standing
/// rather than become a literal the program's own `i32` cannot hold.
#[test]
fn test_fold_i32_min_divided_by_negative_one_is_declined() {
    let quotient = arith_at(
        ArithOp::Div,
        lit_at(I32_MIN, HirType::I32),
        lit_at(NEG_ONE, HirType::I32),
        HirType::I32,
    );
    assert!(matches!(fold_once(quotient), HirExprKind::ArithBinary(_)));
    let halved = arith_at(
        ArithOp::Div,
        lit_at(I32_MIN, HirType::I32),
        lit_at(1, HirType::I32),
        HirType::I32,
    );
    assert!(matches!(fold_once(halved), HirExprKind::IntLiteral(v) if v == I32_MIN));
}

/// Division by a literal zero is left for sema's E0019 to report and never
/// becomes a folded value.
#[test]
fn test_fold_division_by_a_literal_zero_is_declined() {
    let quotient = arith_at(
        ArithOp::Div,
        lit_at(SEVEN, HirType::I32),
        lit_at(0, HirType::I32),
        HirType::I32,
    );
    assert!(matches!(fold_once(quotient), HirExprKind::ArithBinary(_)));
    let exact = arith_at(
        ArithOp::Div,
        lit_at(SEVEN, HirType::I32),
        lit_at(1, HirType::I32),
        HirType::I32,
    );
    assert!(matches!(fold_once(exact), HirExprKind::IntLiteral(v) if v == SEVEN));
}

/// The remainder by a literal zero is refused in the same way as the quotient.
#[test]
fn test_fold_remainder_by_a_literal_zero_is_declined() {
    let remainder = arith_at(
        ArithOp::Mod,
        lit_at(SEVEN, HirType::I32),
        lit_at(0, HirType::I32),
        HirType::I32,
    );
    assert!(matches!(fold_once(remainder), HirExprKind::ArithBinary(_)));
    let inside = arith_at(
        ArithOp::Mod,
        lit_at(SEVEN, HirType::I32),
        lit_at(EIGHT, HirType::I32),
        HirType::I32,
    );
    assert!(matches!(fold_once(inside), HirExprKind::IntLiteral(v) if v == SEVEN));
}

/// A shift count equal to the operand width is poison at the instruction,
/// so it is not folded; a count inside the width is.
#[test]
fn test_fold_shift_count_at_the_operand_width_is_declined() {
    let past_width = bit_at(
        BitOp::Shl,
        lit_at(1, HirType::I32),
        lit_at(SHIFT_PAST_I32, HirType::I32),
        HirType::I32,
    );
    assert!(matches!(fold_once(past_width), HirExprKind::BitBinary(_)));
    let inside = bit_at(
        BitOp::Shl,
        lit_at(1, HirType::I32),
        lit_at(FOUR, HirType::I32),
        HirType::I32,
    );
    assert!(matches!(fold_once(inside), HirExprKind::IntLiteral(v) if v == SIXTEEN));
}

/// `1 << 31` over an `i32` is the sign bit, which the instruction produces by
/// dropping the bit that leaves the width; the fold must produce the same.
#[test]
fn test_fold_left_shift_into_the_i32_sign_bit_wraps_to_min() {
    let shifted = bit_at(
        BitOp::Shl,
        lit_at(1, HirType::I32),
        lit_at(SHIFT_INTO_SIGN_I32, HirType::I32),
        HirType::I32,
    );
    assert!(matches!(fold_once(shifted), HirExprKind::IntLiteral(v) if v == I32_MIN));
}

/// The same wrap at the 64-bit width, where the carrier `i128` holds `2^63`
/// and only the width's own wrap brings it back to `i64::MIN`.
#[test]
fn test_fold_left_shift_into_the_i64_sign_bit_wraps_to_min() {
    let shifted = bit_at(
        BitOp::Shl,
        lit_at(1, HirType::I64),
        lit_at(SHIFT_INTO_SIGN_I64, HirType::I64),
        HirType::I64,
    );
    assert!(matches!(fold_once(shifted), HirExprKind::IntLiteral(v) if v == I64_MIN));
}

/// `>>>` masks the operand to its width before shifting, so `-1 >>> 1` over an
/// `i32` is the largest positive `i32`; `>>` keeps the sign and gives `-1`.
#[test]
fn test_fold_logical_and_arithmetic_right_shift_differ_on_a_negative_operand() {
    let logical = bit_at(
        BitOp::Ushr,
        lit_at(NEG_ONE, HirType::I32),
        lit_at(1, HirType::I32),
        HirType::I32,
    );
    assert!(matches!(fold_once(logical), HirExprKind::IntLiteral(v) if v == I32_MAX));
    let arithmetic = bit_at(
        BitOp::Shr,
        lit_at(NEG_ONE, HirType::I32),
        lit_at(1, HirType::I32),
        HirType::I32,
    );
    assert!(matches!(fold_once(arithmetic), HirExprKind::IntLiteral(v) if v == NEG_ONE));
}

/// Unsigned subtraction below zero has no `u32` value; the fold must refuse
/// it, and an in-range subtraction at the same type still folds.
#[test]
fn test_fold_unsigned_underflow_is_declined() {
    let underflow = arith_at(
        ArithOp::Sub,
        lit_at(0, HirType::U32),
        lit_at(1, HirType::U32),
        HirType::U32,
    );
    assert!(matches!(fold_once(underflow), HirExprKind::ArithBinary(_)));
    let in_range = arith_at(
        ArithOp::Sub,
        lit_at(5, HirType::U32),
        lit_at(1, HirType::U32),
        HirType::U32,
    );
    assert!(matches!(fold_once(in_range), HirExprKind::IntLiteral(v) if v == FOUR));
}

/// A `u8` sum past 255 is not a `u8` value and is not folded, while a sum that
/// fits the same type is.
#[test]
fn test_fold_unsigned_byte_overflow_is_declined() {
    let overflow = arith_at(
        ArithOp::Add,
        lit_at(TWO_HUNDRED, HirType::U8),
        lit_at(ONE_HUNDRED, HirType::U8),
        HirType::U8,
    );
    assert!(matches!(fold_once(overflow), HirExprKind::ArithBinary(_)));
    let fits = arith_at(
        ArithOp::Add,
        lit_at(ONE_HUNDRED, HirType::U8),
        lit_at(TWENTY_SEVEN, HirType::U8),
        HirType::U8,
    );
    assert!(matches!(fold_once(fits), HirExprKind::IntLiteral(v) if v == ONE_TWENTY_SEVEN));
}

/// An intermediate that leaves its `i8` operation width makes the whole tree
/// refuse to fold, because the running program wraps that intermediate. The
/// same tree with an in-width intermediate folds.
#[test]
fn test_fold_intermediate_overflow_at_i8_is_declined() {
    let within = arith_at(
        ArithOp::Sub,
        arith_at(
            ArithOp::Add,
            lit_at(ONE_HUNDRED, HirType::I8),
            lit_at(TWENTY_SEVEN, HirType::I8),
            HirType::I8,
        ),
        lit_at(TWENTY_SEVEN, HirType::I8),
        HirType::I8,
    );
    assert!(matches!(fold_once(within), HirExprKind::IntLiteral(v) if v == ONE_HUNDRED));
    let past = arith_at(
        ArithOp::Sub,
        arith_at(
            ArithOp::Add,
            lit_at(ONE_HUNDRED, HirType::I8),
            lit_at(ONE_HUNDRED, HirType::I8),
            HirType::I8,
        ),
        lit_at(ONE_HUNDRED, HirType::I8),
        HirType::I8,
    );
    assert!(matches!(fold_once(past), HirExprKind::ArithBinary(_)));
}

/// `-i32::MIN` has no `i32` value; the negation must stay a program operation.
#[test]
fn test_fold_negation_of_i32_min_is_declined() {
    let negated = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Unary(HirUnaryExpr {
            exactness: Default::default(),
            op: UnaryOp::Neg,
            operand: Box::new(lit_at(I32_MIN, HirType::I32)),
        }),
    );
    assert!(matches!(fold_once(negated), HirExprKind::Unary(_)));
}

/// Float arithmetic is never folded by this pass; the same shape at an integer
/// type does fold, so the float refusal is the type gate and not a dead pass.
#[test]
fn test_fold_float_typed_arithmetic_is_left_standing() {
    let float_sum = arith_at(
        ArithOp::Add,
        lit_at(2, HirType::F64),
        lit_at(3, HirType::F64),
        HirType::F64,
    );
    assert!(matches!(fold_once(float_sum), HirExprKind::ArithBinary(_)));
    let int_sum = arith_at(
        ArithOp::Add,
        lit_at(2, HirType::I32),
        lit_at(3, HirType::I32),
        HirType::I32,
    );
    assert!(matches!(fold_once(int_sum), HirExprKind::IntLiteral(v) if v == FIVE));
}

/// `&x` names the binding's storage, so substituting its literal would take
/// the address of a non-lvalue; a bare read of the same constant still folds.
#[test]
fn test_substitute_address_taken_local_is_left_standing() {
    let mut folder = folder_with(LetPropagation::Substitute);
    folder.constants.insert(LocalId::new(0), SIXTEEN);
    let mut address = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::AddrOf(Box::new(local_expr(0))),
    );
    folder.visit_expr(&mut address);
    assert!(matches!(
        &address.kind,
        HirExprKind::AddrOf(inner) if matches!(inner.kind, HirExprKind::Local(_))
    ));
    let mut bare = local_expr(0);
    folder.visit_expr(&mut bare);
    assert!(matches!(bare.kind, HirExprKind::IntLiteral(v) if v == SIXTEEN));
}

/// A global whose value does not fit its declared type is not substituted;
/// an in-range global of the same type is.
#[test]
fn test_substitute_out_of_range_global_is_left_standing() {
    let mut out_of_range = program_reading_a_global(
        HirType::I8,
        axle_hir::program::HirConstValue::Int(TWO_HUNDRED),
    );
    let _ = fold_program(
        &mut out_of_range,
        LetPropagation::Substitute,
        AllocationOperands::Fold,
    );
    assert!(matches!(only_expr(&out_of_range), HirExprKind::Global(_)));
    let mut in_range = program_reading_a_global(
        HirType::I8,
        axle_hir::program::HirConstValue::Int(ONE_HUNDRED),
    );
    let _ = fold_program(
        &mut in_range,
        LetPropagation::Substitute,
        AllocationOperands::Fold,
    );
    assert!(matches!(only_expr(&in_range), HirExprKind::IntLiteral(v) if *v == ONE_HUNDRED));
}

/// `16 * 8` at `i8` is `128`, which the type cannot hold.
#[test]
fn test_fold_i8_multiplication_overflow_is_declined() {
    let product = arith_at(
        ArithOp::Mul,
        lit_at(SIXTEEN, HirType::I8),
        lit_at(EIGHT, HirType::I8),
        HirType::I8,
    );
    assert!(matches!(fold_once(product), HirExprKind::ArithBinary(_)));
}

/// The logical shift of `i8::MIN` masks to the eight bits first, so it yields
/// `64`; without the mask the arithmetic result `-64` would be folded.
#[test]
fn test_fold_logical_right_shift_at_i8_masks_the_sign_bit() {
    let logical = bit_at(
        BitOp::Ushr,
        lit_at(I8_MIN, HirType::I8),
        lit_at(1, HirType::I8),
        HirType::I8,
    );
    assert!(matches!(fold_once(logical), HirExprKind::IntLiteral(v) if v == SIXTY_FOUR));
}

// ── scenarios the straight cases do not reach ──────────────────────────────

const U64_MAX: i128 = u64::MAX as i128;
const SIGN_BIT_OF_U64: i128 = 1 << 63;
const BYTE_MASK: i128 = 255;
const NEG_SEVEN: i128 = -7;
const NEG_TWO: i128 = -2;
const THREE: i128 = 3;
const TWO: i128 = 2;
const CHAIN_LENGTH: i128 = 1_500;
const EXACT_IN_F64: i128 = 1 << 53;
const SHIFT_PAST_I64: i128 = 64;
const FIVE_THOUSAND_THREE_HUNDRED: i128 = 300;

fn local_at(id: u32, ty: HirType) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        ty,
        HirExprKind::Local(LocalId::new(id)),
    )
}

fn float_lit(value: f64, ty: HirType) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        ty,
        HirExprKind::FloatLiteral(value),
    )
}

fn declare(id: u32, ty: HirType, init: HirExpr, mutability: Mutability) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(id),
            name: "v".into(),
            ty,
            init: Some(init),
            mutability,
        }),
        Span::dummy(),
    )
}

fn ret(value: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Return(Some(value)), Span::dummy())
}

fn function_of(stmts: Vec<HirStmt>) -> HirFunction {
    HirFunction {
        name: "f".into(),
        kind: HirFunctionKind::Free,
        body: axle_hir::stmt::HirBlock::new(stmts, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    }
}

fn program_of(functions: Vec<HirFunction>) -> HirProgram {
    let mut program = HirProgram::new();
    for function in functions {
        program.push_function(function);
    }
    program
}

/// What function `index` returns, after the fold.
fn returned(program: &HirProgram, index: usize) -> &HirExprKind {
    let last = program.functions[index]
        .body
        .stmts
        .last()
        .expect("the function ends in a return");
    let HirStmtKind::Return(Some(value)) = &last.kind else {
        panic!("the last statement is a return");
    };
    &value.kind
}

fn substitute_all(program: &mut HirProgram) {
    let _ = fold_program(
        program,
        LetPropagation::Substitute,
        AllocationOperands::Fold,
    );
}

/// The fold of `e` is either the value the running program computes or `e`
/// itself: the one outcome it may never have is another value.
fn assert_folds_or_stays(e: HirExpr, expected: i128, what: &str) {
    if let HirExprKind::IntLiteral(value) = fold_once(e) {
        assert_eq!(value, expected, "{what}");
    }
}

fn float_value(e: &HirExpr) -> f64 {
    let HirExprKind::FloatLiteral(value) = e.kind else {
        panic!("expected a float literal, got {:?}", e.kind);
    };
    value
}

fn folded(mut e: HirExpr) -> HirExpr {
    folder_with(LetPropagation::ConstOnly).visit_expr(&mut e);
    e
}

// Integer evaluation: the values a machine computes, not the ones arithmetic does.

#[test]
fn test_fold_division_and_remainder_truncate_toward_zero() {
    for (op, lhs, rhs, expected) in [
        (ArithOp::Div, NEG_SEVEN, TWO, -THREE),
        (ArithOp::Mod, NEG_SEVEN, TWO, -1),
        (ArithOp::Div, SEVEN, NEG_TWO, -THREE),
        (ArithOp::Mod, SEVEN, NEG_TWO, 1),
    ] {
        let e = binop(op, lit(lhs), lit(rhs));
        assert!(
            matches!(fold_once(e), HirExprKind::IntLiteral(v) if v == expected),
            "{lhs} {op:?} {rhs}"
        );
    }
}

/// The carrier is `i128`: two `u64::MAX` multiply past it, and the fold must
/// decline rather than wrap or abort.
#[test]
fn test_fold_product_past_the_carrier_width_is_declined() {
    let product = arith_at(
        ArithOp::Mul,
        lit_at(U64_MAX, HirType::U64),
        lit_at(U64_MAX, HirType::U64),
        HirType::U64,
    );
    assert!(matches!(fold_once(product), HirExprKind::ArithBinary(_)));
}

/// `x % -1` over the type's minimum traps on the machine; a folded `0` would
/// turn that trap into a value.
#[test]
fn test_fold_minimum_remainder_negative_one_is_declined() {
    for (min, ty) in [(I32_MIN, HirType::I32), (I64_MIN, HirType::I64)] {
        let remainder = arith_at(
            ArithOp::Mod,
            lit_at(min, ty.clone()),
            lit_at(NEG_ONE, ty.clone()),
            ty.clone(),
        );
        assert!(
            matches!(fold_once(remainder), HirExprKind::ArithBinary(_)),
            "{ty:?}"
        );
    }
}

#[test]
fn test_fold_unsigned_intermediate_wrap_never_changes_the_value() {
    // `3 - 5 + 10` over `u32`: the middle wraps on the machine and the end is
    // still 8, so declining and answering 8 are both right; anything else is not.
    let wrapped = arith_at(
        ArithOp::Add,
        arith_at(
            ArithOp::Sub,
            lit_at(THREE, HirType::U32),
            lit_at(FIVE, HirType::U32),
            HirType::U32,
        ),
        lit_at(10, HirType::U32),
        HirType::U32,
    );
    assert_folds_or_stays(wrapped, 8, "3 - 5 + 10 : u32");
}

#[test]
fn test_fold_complement_keeps_the_width_of_its_type() {
    for (operand, ty, expected) in [
        (0, HirType::U8, BYTE_MASK),
        (0, HirType::I32, NEG_ONE),
        (BYTE_MASK, HirType::I32, -(BYTE_MASK + 1)),
    ] {
        let complement = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty.clone(),
            HirExprKind::Unary(HirUnaryExpr {
                exactness: Default::default(),
                op: UnaryOp::BitNot,
                operand: Box::new(lit_at(operand, ty.clone())),
            }),
        );
        assert_folds_or_stays(complement, expected, &format!("~{operand} : {ty:?}"));
    }
}

#[test]
fn test_fold_bitwise_operators_over_negative_operands() {
    for (op, lhs, rhs, expected) in [
        (BitOp::And, NEG_ONE, BYTE_MASK, BYTE_MASK),
        (BitOp::Or, -8, THREE, -5),
        (BitOp::Xor, NEG_ONE, 240, -241),
    ] {
        let e = bit_at(op, lit(lhs), lit(rhs), HirType::I32);
        assert_folds_or_stays(e, expected, &format!("{lhs} {op:?} {rhs}"));
    }
}

#[test]
fn test_fold_shift_by_a_negative_or_oversized_count_is_declined() {
    for (count, ty) in [
        (NEG_ONE, HirType::I32),
        (SHIFT_PAST_I64, HirType::I64),
        (SHIFT_PAST_I32, HirType::I32),
    ] {
        let shifted = bit_at(
            BitOp::Shl,
            lit_at(1, ty.clone()),
            lit_at(count, ty.clone()),
            ty.clone(),
        );
        assert!(
            matches!(fold_once(shifted), HirExprKind::BitBinary(_)),
            "1 << {count} : {ty:?}"
        );
    }
}

#[test]
fn test_fold_unsigned_shift_into_the_top_bit_and_out_of_it() {
    let into = bit_at(
        BitOp::Shl,
        lit_at(1, HirType::U64),
        lit_at(SHIFT_INTO_SIGN_I64, HirType::U64),
        HirType::U64,
    );
    assert_folds_or_stays(into, SIGN_BIT_OF_U64, "1 << 63 : u64");

    let out = bit_at(
        BitOp::Shl,
        bit_at(
            BitOp::Shl,
            lit_at(1, HirType::U64),
            lit_at(SHIFT_INTO_SIGN_I64, HirType::U64),
            HirType::U64,
        ),
        lit_at(1, HirType::U64),
        HirType::U64,
    );
    assert_folds_or_stays(out, 0, "(1 << 63) << 1 : u64");
}

/// A program is not bounded by what a test writes: a long chain of additions
/// folds without exhausting anything, and to the right sum.
#[test]
fn test_fold_a_long_chain_of_additions() {
    let mut chain = lit(1);
    for _ in 0..CHAIN_LENGTH {
        chain = add(chain, lit(1));
    }
    let e = folded(chain);

    assert!(matches!(e.kind, HirExprKind::IntLiteral(v) if v == CHAIN_LENGTH + 1));
}

// Conversions of constants into floats.

#[test]
fn test_fold_a_conversion_folds_its_operand_first() {
    let e = folded(cast_to(
        add(lit(2), lit(3)),
        HirType::F32,
        CastKind::IntToFloat,
    ));

    assert_eq!(e.ty, HirType::F32);
    assert_eq!(float_value(&e), 5.0);
}

/// `(0.1 as f32) as f64` is the `f32` nearest `0.1` read in double width, which
/// is not `0.1`.
#[test]
fn test_fold_a_double_conversion_keeps_the_single_precision_rounding() {
    let narrowed = cast_to(
        float_lit(0.1, HirType::F64),
        HirType::F32,
        CastKind::FloatTruncation,
    );
    let e = folded(cast_to(narrowed, HirType::F64, CastKind::FloatWidening));

    assert_eq!(e.ty, HirType::F64);
    assert_eq!(float_value(&e), f64::from(0.1_f32));
    assert_ne!(float_value(&e), 0.1);
}

/// 16777217 is exact in `f64` and rounds in `f32`: going through both must
/// land on the neighbour the machine picks.
#[test]
fn test_fold_an_exact_double_rounds_once_on_its_way_to_single() {
    let wide = cast_to(lit(EXACT_IN_F32 + 1), HirType::F64, CastKind::IntToFloat);
    let e = folded(cast_to(wide, HirType::F32, CastKind::FloatTruncation));

    assert_eq!(float_value(&e), EXACT_IN_F32 as f64);
}

#[test]
fn test_fold_a_conversion_past_the_single_range_is_infinite() {
    let e = folded(cast_to(
        float_lit(1e39, HirType::F64),
        HirType::F32,
        CastKind::FloatTruncation,
    ));

    assert!(float_value(&e).is_infinite());
}

#[test]
fn test_fold_a_conversion_keeps_nan_and_the_sign_of_zero() {
    let nan = folded(cast_to(
        float_lit(f64::NAN, HirType::F64),
        HirType::F32,
        CastKind::FloatTruncation,
    ));
    assert!(float_value(&nan).is_nan());

    let zero = folded(cast_to(
        float_lit(-0.0, HirType::F64),
        HirType::F32,
        CastKind::FloatTruncation,
    ));
    assert!(float_value(&zero).is_sign_negative());
}

#[test]
fn test_fold_the_exact_integer_range_of_a_double_ends_at_two_to_the_53() {
    for (value, folds) in [
        (EXACT_IN_F64, true),
        (EXACT_IN_F64 + 1, false),
        (-EXACT_IN_F64, true),
        (I64_MIN, false),
    ] {
        let e = folded(cast_to(
            lit_at(value, HirType::I64),
            HirType::F64,
            CastKind::IntToFloat,
        ));
        assert_eq!(
            matches!(e.kind, HirExprKind::FloatLiteral(_)),
            folds,
            "{value}"
        );
    }
}

#[test]
fn test_fold_a_conversion_into_a_nullable_float_stays() {
    let nullable = HirType::Nullable(Box::new(HirType::F32));
    let e = folded(cast_to(lit(THREE), nullable, CastKind::IntToFloat));

    assert!(matches!(e.kind, HirExprKind::Cast(_)));
}

// What a local may be replaced by, and what it may not.

#[test]
fn test_substitute_a_chain_of_constants_folds_in_one_pass() {
    let mut program = program_of(vec![function_of(vec![
        declare(0, HirType::I32, add(lit(2), lit(3)), Mutability::Immutable),
        declare(
            1,
            HirType::I32,
            local_at(0, HirType::I32),
            Mutability::Immutable,
        ),
        ret(local_at(1, HirType::I32)),
    ])]);
    substitute_all(&mut program);

    assert!(matches!(returned(&program, 0), HirExprKind::IntLiteral(5)));
}

#[test]
fn test_substitute_a_constant_converted_to_a_float() {
    let mut program = program_of(vec![function_of(vec![
        declare(0, HirType::I32, lit(THREE), Mutability::Immutable),
        ret(cast_to(
            local_at(0, HirType::I32),
            HirType::F32,
            CastKind::IntToFloat,
        )),
    ])]);
    substitute_all(&mut program);

    assert!(matches!(returned(&program, 0), HirExprKind::FloatLiteral(v) if *v == 3.0));
}

/// A `var` the body never writes is as constant as a `let`, and a `let` built
/// from it is constant in turn.
#[test]
fn test_substitute_follows_an_unwritten_var_into_a_let() {
    let mut program = program_of(vec![function_of(vec![
        declare(0, HirType::I32, lit(FOUR), Mutability::Mutable),
        declare(
            1,
            HirType::I32,
            add(local_at(0, HirType::I32), lit(1)),
            Mutability::Immutable,
        ),
        ret(local_at(1, HirType::I32)),
    ])]);
    substitute_all(&mut program);

    assert!(matches!(returned(&program, 0), HirExprKind::IntLiteral(5)));
}

#[test]
fn test_substitute_stops_at_a_var_the_body_writes() {
    let mut program = program_of(vec![function_of(vec![
        declare(0, HirType::I32, lit(1), Mutability::Mutable),
        assign_to(0),
        declare(
            1,
            HirType::I32,
            local_at(0, HirType::I32),
            Mutability::Immutable,
        ),
        ret(local_at(1, HirType::I32)),
    ])]);
    substitute_all(&mut program);

    assert!(matches!(returned(&program, 0), HirExprKind::Local(_)));
}

#[test]
fn test_substitute_stops_at_a_var_whose_address_is_taken() {
    let mut program = program_of(vec![function_of(vec![
        declare(0, HirType::I32, lit(FIVE), Mutability::Mutable),
        stmt_of(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Ptr(Some(Box::new(HirType::I32))),
            HirExprKind::AddrOf(Box::new(local_at(0, HirType::I32))),
        )),
        ret(local_at(0, HirType::I32)),
    ])]);
    substitute_all(&mut program);

    assert!(matches!(returned(&program, 0), HirExprKind::Local(_)));
}

/// Local ids restart in every body: a constant recorded in one function must
/// not follow the same id into the next.
#[test]
fn test_substitute_does_not_carry_a_constant_into_the_next_function() {
    let unknown = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(0)),
    );
    let mut program = program_of(vec![
        function_of(vec![
            declare(0, HirType::I32, lit(FIVE), Mutability::Immutable),
            ret(local_at(0, HirType::I32)),
        ]),
        function_of(vec![
            declare(0, HirType::I32, unknown, Mutability::Immutable),
            ret(local_at(0, HirType::I32)),
        ]),
    ]);
    substitute_all(&mut program);

    assert!(matches!(returned(&program, 0), HirExprKind::IntLiteral(5)));
    assert!(matches!(returned(&program, 1), HirExprKind::Local(_)));
}

/// A lambda is its own scope: it reads none of its enclosing function's
/// constants, and folds the ones it declares itself.
#[test]
fn test_substitute_keeps_a_lambda_apart_from_its_enclosing_function() {
    let mut program = program_of(vec![function_of(vec![
        declare(0, HirType::I32, lit(FIVE), Mutability::Immutable),
        ret(local_at(0, HirType::I32)),
    ])]);
    let lambda_body = |stmts: Vec<HirStmt>| HirLambda {
        id: LambdaId(0),
        params: Vec::new(),
        return_type: HirType::I32,
        body: axle_hir::stmt::HirBlock::new(stmts, Span::dummy()),
        is_async: false,
        span: Span::dummy(),
    };
    program
        .lambdas
        .push(lambda_body(vec![ret(local_at(0, HirType::I32))]));
    program.lambdas.push(lambda_body(vec![
        declare(1, HirType::I32, lit(SEVEN), Mutability::Immutable),
        ret(local_at(1, HirType::I32)),
    ]));
    substitute_all(&mut program);

    let lambda_result = |index: usize| {
        let HirStmtKind::Return(Some(value)) =
            &program.lambdas[index].body.stmts.last().unwrap().kind
        else {
            panic!("a lambda ends in a return");
        };
        value.kind.clone()
    };
    assert!(matches!(lambda_result(0), HirExprKind::Local(_)));
    assert!(matches!(lambda_result(1), HirExprKind::IntLiteral(7)));
}

#[test]
fn test_substitute_never_writes_a_value_the_read_cannot_hold() {
    let mut folder = folder_with(LetPropagation::Substitute);
    folder
        .constants
        .insert(LocalId::new(0), FIVE_THOUSAND_THREE_HUNDRED);
    folder.constants.insert(LocalId::new(1), NEG_ONE);

    for (id, ty, folds) in [
        (0, HirType::I32, true),
        (0, HirType::U8, false),
        (1, HirType::I32, true),
        (1, HirType::U32, false),
    ] {
        let mut read = local_at(id, ty.clone());
        folder.visit_expr(&mut read);
        assert_eq!(
            matches!(read.kind, HirExprKind::IntLiteral(_)),
            folds,
            "local {id} read as {ty:?}"
        );
    }
}

#[test]
fn test_substitute_never_records_a_float_binding() {
    let mut program = program_of(vec![function_of(vec![
        declare(
            0,
            HirType::F64,
            float_lit(1.5, HirType::F64),
            Mutability::Immutable,
        ),
        ret(local_at(0, HirType::F64)),
    ])]);
    substitute_all(&mut program);

    assert!(matches!(returned(&program, 0), HirExprKind::Local(_)));
}

#[test]
fn test_substitute_a_global_inside_arithmetic_only_when_asked() {
    let build = || {
        let mut program =
            program_reading_a_global(HirType::I32, axle_hir::program::HirConstValue::Int(64));
        let read = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Global(axle_hir_core::ids::GlobalId::new(0)),
        );
        program.functions[0].body.stmts = vec![ret(add(read, lit(1)))];
        program
    };

    let mut substituted = build();
    substitute_all(&mut substituted);
    assert!(matches!(
        returned(&substituted, 0),
        HirExprKind::IntLiteral(65)
    ));

    let mut kept = build();
    let _ = fold_program(
        &mut kept,
        LetPropagation::ConstOnly,
        AllocationOperands::Fold,
    );
    assert!(matches!(returned(&kept, 0), HirExprKind::ArithBinary(_)));
}

// The allocation verdict.

#[test]
fn test_folding_an_allocation_fill_reports_changed() {
    let mut program = program_with_array_repeat_of(add(lit(1), lit(1)), lit(EIGHT));

    assert_eq!(
        fold_program(
            &mut program,
            LetPropagation::ConstOnly,
            AllocationOperands::Fold
        ),
        Changed::Yes
    );
}

/// `new f32[8]` filled with `3 as f32` becomes a constant fill by the
/// conversion's fold, and that is the transition the verdict reports.
#[test]
fn test_folding_a_converted_fill_reports_changed_and_keeping_it_does_not() {
    let fill = || cast_to(lit(THREE), HirType::F32, CastKind::IntToFloat);

    let mut folded_run = program_with_array_repeat_of(fill(), lit(EIGHT));
    assert_eq!(
        fold_program(
            &mut folded_run,
            LetPropagation::ConstOnly,
            AllocationOperands::Fold
        ),
        Changed::Yes
    );

    let mut kept_run = program_with_array_repeat_of(fill(), lit(EIGHT));
    assert_eq!(
        fold_program(
            &mut kept_run,
            LetPropagation::ConstOnly,
            AllocationOperands::Keep
        ),
        Changed::No
    );
    let HirStmtKind::Expression(repeat) = &kept_run.functions[0].body.stmts[0].kind else {
        panic!("the body is the one allocation statement");
    };
    let HirExprKind::ArrayRepeat { value, .. } = &repeat.kind else {
        panic!("the statement is an array repeat");
    };
    assert!(matches!(value.kind, HirExprKind::Cast(_)));
}

#[test]
fn test_keeping_an_allocation_leaves_the_arithmetic_under_it_standing() {
    let mut program = program_with_array_repeat_of(add(lit(2), lit(3)), lit(EIGHT));
    let _ = fold_program(
        &mut program,
        LetPropagation::ConstOnly,
        AllocationOperands::Keep,
    );
    let HirStmtKind::Expression(repeat) = &program.functions[0].body.stmts[0].kind else {
        panic!("the body is the one allocation statement");
    };
    let HirExprKind::ArrayRepeat { value, .. } = &repeat.kind else {
        panic!("the statement is an array repeat");
    };

    assert!(matches!(value.kind, HirExprKind::ArithBinary(_)));
}

#[test]
fn test_a_runtime_allocation_count_reports_unchanged() {
    let unknown = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(0)),
    );
    let mut program = program_with_array_repeat(unknown);

    assert_eq!(
        fold_program(
            &mut program,
            LetPropagation::ConstOnly,
            AllocationOperands::Fold
        ),
        Changed::No
    );
}

/// A second run over a folded program has nothing to report and nothing to move.
#[test]
fn test_folding_twice_changes_nothing_the_second_time() {
    let mut program = program_with_array_repeat(add(lit(2), lit(4)));
    let first = fold_program(
        &mut program,
        LetPropagation::ConstOnly,
        AllocationOperands::Fold,
    );
    let second = fold_program(
        &mut program,
        LetPropagation::ConstOnly,
        AllocationOperands::Fold,
    );

    assert_eq!((first, second), (Changed::Yes, Changed::No));
}
