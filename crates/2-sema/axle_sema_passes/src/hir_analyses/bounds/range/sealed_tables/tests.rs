//! Tests for the sealed-table element intervals: what seals a table, what
//! unseals it, and the read transfer that consumes the result.
//!
//! The hand-built bodies only prove agreement with this module's model of what
//! sema emits; the paired front-end samples under
//! `tests/samples/compile_pass/optimize/` are the other half.

use std::cell::RefCell;
use std::collections::HashMap;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LambdaId, LocalId, ParamId};
use axle_hir_core::ops::{ArithOp, BitOp, CastKind, CompoundOp, IncDecOp};
use axle_hir_core::stamp::Stamped;
use axle_hir_core::ty::{ArraySize, HirType, ScalarSignedness};
use axle_hir_core::verdict::{
    AccessBytes, BoundsCheckPolicy, FillElision, HirLenSource, IndexSignedness,
};
use axle_interval::Interval;

use axle_hir::expr::{
    Capture, CaptureMode, CaptureSource, EnvTier, HirArithBinary, HirArrayLen, HirAssignExpr,
    HirBitBinary, HirCallExpr, HirCallTarget, HirCastExpr, HirClosure, HirCompoundExpr, HirExpr,
    HirExprKind, HirIncDecExpr, HirIndexExpr, HirLValue,
};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use super::element_ranges;
use crate::hir_analyses::range::env::Env;
use crate::hir_analyses::range::eval::eval;
use crate::hir_analyses::range::{self, RangeCtx, RangeMode};

const LEN: u64 = 8;

fn table() -> LocalId {
    LocalId::new(0)
}

fn other() -> LocalId {
    LocalId::new(1)
}

fn node(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::FIRST, Span::dummy(), ty, kind)
}

fn lit(ty: HirType, n: i128) -> HirExpr {
    node(ty, HirExprKind::IntLiteral(n))
}

fn array_of(elem: HirType, len: u64) -> HirType {
    HirType::Array {
        elem: Box::new(elem),
        size: ArraySize::Static(len),
    }
}

fn local(id: LocalId, ty: HirType) -> HirExpr {
    node(ty, HirExprKind::Local(id))
}

fn stmt(kind: HirStmtKind) -> HirStmt {
    HirStmt::new(kind, Span::dummy())
}

fn expression(expr: HirExpr) -> HirStmt {
    stmt(HirStmtKind::Expression(expr))
}

fn declare(id: LocalId, ty: HirType, init: Option<HirExpr>) -> HirStmt {
    stmt(HirStmtKind::VariableDecl(HirVariableDecl {
        local: id,
        name: format!("v{}", id.0),
        ty,
        init,
        mutability: Mutability::Mutable,
    }))
}

/// `T[LEN](0)` — the zero-filled form of a fixed-size table.
fn zeroed(elem: HirType) -> HirExpr {
    node(
        HirType::HeapOwned(Box::new(elem.clone())),
        HirExprKind::ArrayRepeat {
            value: Box::new(lit(elem, 0)),
            count: Box::new(lit(HirType::I64, i128::from(LEN))),
            fill_elision: FillElision::Written,
            strategy: Default::default(),
            fill_byte: None,
            headered: false,
            count_proof: Default::default(),
            data_init: Default::default(),
        },
    )
}

fn declare_zeroed_i32_table() -> HirStmt {
    declare(
        table(),
        array_of(HirType::I32, LEN),
        Some(zeroed(HirType::I32)),
    )
}

/// `T[LEN](v)` with the fill elided — the shape `unzeroed_alloc` stamps when an
/// immediately-following loop overwrites every cell.
fn uninit_filled(elem: HirType) -> HirExpr {
    node(
        HirType::HeapOwned(Box::new(elem.clone())),
        HirExprKind::ArrayRepeat {
            value: Box::new(lit(elem, 0)),
            count: Box::new(lit(HirType::I64, i128::from(LEN))),
            fill_elision: FillElision::Elided,
            strategy: Default::default(),
            fill_byte: None,
            headered: false,
            count_proof: Default::default(),
            data_init: Default::default(),
        },
    )
}

fn declare_uninit_i32_table() -> HirStmt {
    declare(
        table(),
        array_of(HirType::I32, LEN),
        Some(uninit_filled(HirType::I32)),
    )
}

fn table_ref() -> HirExpr {
    local(table(), array_of(HirType::I32, LEN))
}

fn cell(id: LocalId, elem: HirType, len: u64, idx: HirExpr) -> HirExpr {
    node(
        elem,
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(local(id, array_of(HirType::I32, len))),
            idx: Box::new(idx),
            idx_signedness: IndexSignedness::Signed,
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            len_source: HirLenSource::Const(len),
            bytes: AccessBytes::default(),
        }),
    )
}

fn table_cell(idx: i128) -> HirExpr {
    cell(table(), HirType::I32, LEN, lit(HirType::I64, idx))
}

fn cell_target(idx: i128) -> HirLValue {
    HirLValue::Index {
        receiver: Box::new(table_ref()),
        idx: Box::new(lit(HirType::I64, idx)),
        idx_signedness: IndexSignedness::Signed,
        check: Stamped::conservative(BoundsCheckPolicy::Checked),
        len_source: HirLenSource::Const(LEN),
        bytes: AccessBytes::default(),
    }
}

/// `table[idx] = value;`
fn store(idx: i128, value: HirExpr) -> HirStmt {
    expression(node(
        HirType::I32,
        HirExprKind::Assign(HirAssignExpr {
            target: cell_target(idx),
            value: Box::new(value),
        }),
    ))
}

/// `x & mask` over an operand nothing is known about.
fn masked_unknown(mask: i128) -> HirExpr {
    node(
        HirType::I32,
        HirExprKind::BitBinary(HirBitBinary {
            signedness: Default::default(),
            op: BitOp::And,
            lhs: Box::new(local(LocalId::new(7), HirType::I32)),
            rhs: Box::new(lit(HirType::I32, mask)),
        }),
    )
}

fn unknown_param() -> HirExpr {
    node(HirType::I32, HirExprKind::Param(ParamId::new(0)))
}

fn body(stmts: Vec<HirStmt>) -> HirBlock {
    HirBlock::new(stmts, Span::dummy())
}

fn ranges_of(stmts: Vec<HirStmt>) -> HashMap<LocalId, Interval> {
    ranges_under_ladder(Vec::new(), stmts)
}

/// [`ranges_of`] with the widening ladder `thresholds` — the moduli and masks the
/// body pins values to, which are the proposals an inductive table is tried at.
fn ranges_under_ladder(thresholds: Vec<i128>, stmts: Vec<HirStmt>) -> HashMap<LocalId, Interval> {
    let ctx = RangeCtx {
        widen_thresholds: thresholds,
        ..RangeCtx::for_test(Default::default())
    };
    element_ranges(&ctx, &body(stmts))
}

fn call_with(arg: HirExpr) -> HirStmt {
    expression(node(
        HirType::Unit,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![arg],
            callee_span: Span::dummy(),
            effect: Default::default(),
        }),
    ))
}

/// A table with one in-range store, followed by `extra`.
fn with_masked_store_then(extra: Vec<HirStmt>) -> Vec<HirStmt> {
    let mut stmts = vec![declare_zeroed_i32_table(), store(1, masked_unknown(3))];
    stmts.extend(extra);
    stmts
}

#[test]
fn test_element_ranges_zero_filled_table_with_masked_store_is_the_mask() {
    let ranges = ranges_of(with_masked_store_then(vec![]));
    assert_eq!(ranges.get(&table()), Some(&Interval::range(0, 3)));
}

#[test]
fn test_element_ranges_joins_every_store_site() {
    let ranges = ranges_of(vec![
        declare_zeroed_i32_table(),
        store(0, lit(HirType::I32, 2)),
        store(1, lit(HirType::I32, 9)),
    ]);
    assert_eq!(ranges.get(&table()), Some(&Interval::range(0, 9)));
}

#[test]
fn test_element_ranges_table_never_stored_is_its_initial_value_alone() {
    let mut zero_table = ranges_of(vec![declare_zeroed_i32_table()]);
    assert_eq!(zero_table.remove(&table()), Some(Interval::constant(0)));
}

#[test]
fn test_element_ranges_element_literal_is_the_join_of_its_elements() {
    let literal = node(
        array_of(HirType::I32, 3),
        HirExprKind::ArrayInit(vec![
            lit(HirType::I32, 5),
            lit(HirType::I32, 1),
            lit(HirType::I32, 3),
        ]),
    );
    let ranges = ranges_of(vec![declare(
        table(),
        array_of(HirType::I32, 3),
        Some(literal),
    )]);
    assert_eq!(ranges.get(&table()), Some(&Interval::range(1, 5)));
}

#[test]
fn test_element_ranges_literal_leaving_a_cell_unnamed_is_not_a_table() {
    let literal = node(
        array_of(HirType::I32, 2),
        HirExprKind::ArrayInit(vec![lit(HirType::I32, 5), lit(HirType::I32, 1)]),
    );
    let ranges = ranges_of(vec![declare(
        table(),
        array_of(HirType::I32, 4),
        Some(literal),
    )]);
    assert!(ranges.is_empty());
}

#[test]
fn test_element_ranges_length_read_and_release_keep_the_table_sealed() {
    let length = expression(node(
        HirType::I64,
        HirExprKind::ArrayLen(HirArrayLen {
            receiver: Box::new(table_ref()),
            len_source: HirLenSource::Const(LEN),
        }),
    ));
    let release = stmt(HirStmtKind::DropArray {
        ptr: table_ref(),
        has_header: false,
        free_size: None,
    });
    let ranges = ranges_of(with_masked_store_then(vec![
        length,
        expression(table_cell(2)),
        release,
    ]));
    assert_eq!(ranges.get(&table()), Some(&Interval::range(0, 3)));
}

#[test]
fn test_element_ranges_passed_to_a_call_is_unsealed() {
    assert!(ranges_of(with_masked_store_then(vec![call_with(table_ref())])).is_empty());
}

#[test]
fn test_element_ranges_returned_table_is_unsealed() {
    let ret = stmt(HirStmtKind::Return(Some(table_ref())));
    assert!(ranges_of(with_masked_store_then(vec![ret])).is_empty());
}

#[test]
fn test_element_ranges_address_of_a_cell_is_unsealed() {
    let address = expression(node(
        HirType::Ptr(Some(Box::new(HirType::I32))),
        HirExprKind::AddrOf(Box::new(table_cell(2))),
    ));
    assert!(ranges_of(with_masked_store_then(vec![address])).is_empty());
}

#[test]
fn test_element_ranges_whole_table_reassignment_is_unsealed() {
    let rebind = expression(node(
        array_of(HirType::I32, LEN),
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(table()),
            value: Box::new(local(other(), array_of(HirType::I32, LEN))),
        }),
    ));
    assert!(ranges_of(with_masked_store_then(vec![rebind])).is_empty());
}

#[test]
fn test_element_ranges_compound_update_of_a_cell_is_unsealed() {
    let update = expression(node(
        HirType::I32,
        HirExprKind::Compound(HirCompoundExpr {
            exactness: Default::default(),
            op: CompoundOp::Arith(ArithOp::Add),
            target: cell_target(2),
            value: Box::new(lit(HirType::I32, 1)),
        }),
    ));
    assert!(ranges_of(with_masked_store_then(vec![update])).is_empty());
}

#[test]
fn test_element_ranges_increment_of_a_cell_is_unsealed() {
    let bump = expression(node(
        HirType::I32,
        HirExprKind::IncDec(HirIncDecExpr {
            exactness: Default::default(),
            target: cell_target(2),
            op: IncDecOp::PostInc,
        }),
    ));
    assert!(ranges_of(with_masked_store_then(vec![bump])).is_empty());
}

#[test]
fn test_element_ranges_cast_of_the_table_is_unsealed() {
    let decay = expression(node(
        HirType::Ptr(None),
        HirExprKind::Cast(HirCastExpr {
            expr: Box::new(table_ref()),
            to: HirType::Ptr(None),
            kind: CastKind::IntWidening,
            signedness: ScalarSignedness::Signed,
            narrowing_fit: Default::default(),
        }),
    ));
    assert!(ranges_of(with_masked_store_then(vec![decay])).is_empty());
}

#[test]
fn test_element_ranges_closure_capture_is_unsealed() {
    let capture = Capture {
        source: CaptureSource::Local(table()),
        ty: array_of(HirType::I32, LEN),
        mode: CaptureMode::ByValueCopy,
        refcount_on_capture: false,
        nullability: Default::default(),
    };
    let closure = expression(node(
        HirType::Unit,
        HirExprKind::Closure(HirClosure {
            fid: FunctionId::new(1),
            captures: vec![capture],
            env_tier: EnvTier::Stack,
            escape: Default::default(),
        }),
    ));
    assert!(ranges_of(with_masked_store_then(vec![closure])).is_empty());
}

#[test]
fn test_element_ranges_unhoisted_lambda_unseals_every_table() {
    let lambda = expression(node(HirType::Unit, HirExprKind::Lambda(LambdaId::new(0))));
    assert!(ranges_of(with_masked_store_then(vec![lambda])).is_empty());
}

#[test]
fn test_element_ranges_store_of_an_unbounded_value_widens_to_the_window() {
    let ranges = ranges_of(vec![
        declare_zeroed_i32_table(),
        store(0, masked_unknown(3)),
        store(1, unknown_param()),
    ]);
    assert!(ranges.is_empty(), "a full-window table says nothing");
}

#[test]
fn test_element_ranges_store_that_reads_the_table_widens_to_the_window() {
    let copy_neighbour = store(
        0,
        node(
            HirType::I32,
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(table_cell(1)),
                to: HirType::I32,
                kind: CastKind::IntWidening,
                signedness: ScalarSignedness::Signed,
                narrowing_fit: Default::default(),
            }),
        ),
    );
    let ranges = ranges_of(vec![declare_zeroed_i32_table(), copy_neighbour]);
    assert!(ranges.is_empty());
}

#[test]
fn test_element_ranges_store_past_a_narrow_element_type_widens_to_its_window() {
    let u8_table = || array_of(HirType::U8, LEN);
    let decl = declare(table(), u8_table(), Some(zeroed(HirType::U8)));
    let wrapping_store = expression(node(
        HirType::U8,
        HirExprKind::Assign(HirAssignExpr {
            target: cell_target(0),
            value: Box::new(lit(HirType::U8, 300)),
        }),
    ));
    assert!(ranges_of(vec![decl.clone(), wrapping_store]).is_empty());

    let fitting_store = expression(node(
        HirType::U8,
        HirExprKind::Assign(HirAssignExpr {
            target: cell_target(0),
            value: Box::new(lit(HirType::U8, 200)),
        }),
    ));
    let ranges = ranges_of(vec![decl, fitting_store]);
    assert_eq!(ranges.get(&table()), Some(&Interval::range(0, 200)));
}

#[test]
fn test_element_ranges_redeclared_local_is_not_a_table() {
    let ranges = ranges_of(vec![
        declare_zeroed_i32_table(),
        declare_zeroed_i32_table(),
        store(0, lit(HirType::I32, 1)),
    ]);
    assert!(ranges.is_empty());
}

#[test]
fn test_element_ranges_initialiser_with_unknown_cells_is_not_a_table() {
    let from_call = node(
        array_of(HirType::I32, LEN),
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![],
            callee_span: Span::dummy(),
            effect: Default::default(),
        }),
    );
    let ranges = ranges_of(vec![
        declare(table(), array_of(HirType::I32, LEN), Some(from_call)),
        store(0, lit(HirType::I32, 1)),
    ]);
    assert!(ranges.is_empty());
}

#[test]
fn test_element_ranges_declaration_without_initialiser_is_not_a_table() {
    let ranges = ranges_of(vec![
        declare(table(), array_of(HirType::I32, LEN), None),
        store(0, lit(HirType::I32, 1)),
    ]);
    assert!(ranges.is_empty());
}

/// `unzeroed_alloc` elided the fill because a loop writes every cell before any
/// read, so a cell holds only a stored value: the table is the join of its
/// stores, and the zero the initializer names is not part of it. Reddens if the
/// flag is read as "unknown cells" (no entry) or as the element join (the zero
/// would widen a store of `[1, 3]` to `[0, 3]`).
#[test]
fn test_element_ranges_unzeroed_fill_table_is_the_join_of_its_stores() {
    let ranges = ranges_of(vec![
        declare_uninit_i32_table(),
        store(0, lit(HirType::I32, 1)),
        store(1, lit(HirType::I32, 3)),
    ]);
    assert_eq!(ranges.get(&table()), Some(&Interval::range(1, 3)));
}

#[test]
fn test_element_ranges_unzeroed_fill_table_with_a_masked_store_is_the_mask() {
    let ranges = ranges_of(vec![
        declare_uninit_i32_table(),
        store(0, masked_unknown(3)),
    ]);
    assert_eq!(ranges.get(&table()), Some(&Interval::range(0, 3)));
}

#[test]
fn test_element_ranges_unzeroed_fill_table_with_an_unbounded_store_is_the_window() {
    let ranges = ranges_of(vec![
        declare_uninit_i32_table(),
        store(0, masked_unknown(3)),
        store(1, unknown_param()),
    ]);
    assert!(ranges.is_empty(), "a full-window table says nothing");
}

#[test]
fn test_element_ranges_unzeroed_fill_table_handed_to_a_call_is_unsealed() {
    let ranges = ranges_of(vec![
        declare_uninit_i32_table(),
        store(0, masked_unknown(3)),
        call_with(table_ref()),
    ]);
    assert!(ranges.is_empty());
}

#[test]
fn test_element_ranges_unzeroed_fill_table_nothing_writes_has_no_entry() {
    assert!(ranges_of(vec![declare_uninit_i32_table()]).is_empty());
}

#[test]
fn test_element_ranges_non_integer_cells_are_not_a_table() {
    let decl = declare(
        table(),
        array_of(HirType::F64, LEN),
        Some(zeroed(HirType::F64)),
    );
    assert!(ranges_of(vec![decl]).is_empty());
}

/// A read of cell `idx` through the evaluator, with `elements` as the context's
/// sealed tables.
fn read_through_eval(elements: HashMap<LocalId, Interval>, elem_ty: HirType) -> Interval {
    let ctx = RangeCtx {
        element_ranges: RefCell::new(elements),
        ..RangeCtx::for_test(Default::default())
    };
    let mut read = cell(table(), elem_ty, LEN, lit(HirType::I64, 0));
    eval(&ctx, &mut Env::new(), &mut read, RangeMode::Measure)
}

#[test]
fn test_eval_index_of_a_sealed_table_reads_the_element_interval() {
    let elements = HashMap::from([(table(), Interval::range(0, 3))]);
    assert_eq!(
        read_through_eval(elements, HirType::I32),
        Interval::range(0, 3)
    );
}

#[test]
fn test_eval_index_of_an_unsealed_table_reads_top() {
    assert_eq!(
        read_through_eval(HashMap::new(), HirType::I32),
        Interval::top()
    );
}

#[test]
fn test_eval_index_whose_type_cannot_hold_the_element_interval_reads_top() {
    let elements = HashMap::from([(table(), Interval::range(0, 300))]);
    assert_eq!(read_through_eval(elements, HirType::U8), Interval::top());
}

/// `let x = counts[table[2]];` — `counts` has four cells.
fn count_through_table(table_stmts: Vec<HirStmt>) -> HirFunction {
    let counts = declare(
        other(),
        array_of(HirType::I32, 4),
        Some(node(
            array_of(HirType::I32, 4),
            HirExprKind::ArrayInit((0..4).map(|_| lit(HirType::I32, 0)).collect()),
        )),
    );
    let through = cell(other(), HirType::I32, 4, table_cell(2));
    let read = declare(LocalId::new(2), HirType::I32, Some(through));
    let mut stmts = table_stmts;
    stmts.push(counts);
    stmts.push(read);
    HirFunction {
        name: "f".into(),
        return_type: HirType::Unit,
        body: body(stmts),
        span: Span::dummy(),
        ..Default::default()
    }
}

/// The policy on the access into the four-cell array.
fn policy_of_counts_access(mut program: HirProgram) -> BoundsCheckPolicy {
    range::run(&mut program);
    struct IndexCheckFinder {
        found: Option<BoundsCheckPolicy>,
    }
    impl HirVisit for IndexCheckFinder {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Index(i) = &e.kind {
                if matches!(i.len_source, HirLenSource::Const(4)) {
                    self.found = Some(i.check.value);
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut finder = IndexCheckFinder { found: None };
    finder.visit_block(&program.functions[0].body);
    finder
        .found
        .expect("the fixture indexes the four-cell array")
}

fn program_of(f: HirFunction) -> HirProgram {
    let mut program = HirProgram::new();
    program.push_function(f);
    program
}

#[test]
fn test_run_index_through_a_sealed_masked_table_elides_the_guard() {
    let f = count_through_table(with_masked_store_then(vec![]));
    assert_eq!(
        policy_of_counts_access(program_of(f)),
        BoundsCheckPolicy::Elided
    );
}

#[test]
fn test_run_index_through_a_table_handed_to_a_call_keeps_the_guard() {
    let f = count_through_table(with_masked_store_then(vec![call_with(table_ref())]));
    assert_eq!(
        policy_of_counts_access(program_of(f)),
        BoundsCheckPolicy::Checked
    );
}

#[test]
fn test_run_index_through_a_table_with_one_wide_store_keeps_the_guard() {
    let f = count_through_table(vec![
        declare_zeroed_i32_table(),
        store(0, masked_unknown(3)),
        store(1, unknown_param()),
    ]);
    assert_eq!(
        policy_of_counts_access(program_of(f)),
        BoundsCheckPolicy::Checked
    );
}

#[test]
fn test_run_index_through_a_table_masked_past_the_array_keeps_the_guard() {
    let f = count_through_table(with_masked_store_then(vec![store(2, masked_unknown(7))]));
    assert_eq!(
        policy_of_counts_access(program_of(f)),
        BoundsCheckPolicy::Checked
    );
}

fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    node(
        HirType::I32,
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I32,
            signedness: ScalarSignedness::Signed,
            exactness: Default::default(),
        }),
    )
}

/// `table[3] = (table[1] + table[2]) % modulus;` — a store computed from the
/// table's own cells.
fn modular_recurrence_store(modulus: i128) -> HirStmt {
    let sum = arith(ArithOp::Add, table_cell(1), table_cell(2));
    store(3, arith(ArithOp::Mod, sum, lit(HirType::I32, modulus)))
}

/// A table zero-filled and written only by [`modular_recurrence_store`].
fn modular_recurrence(modulus: i128) -> Vec<HirStmt> {
    vec![
        declare_zeroed_i32_table(),
        modular_recurrence_store(modulus),
    ]
}

#[test]
fn test_element_ranges_self_reading_modular_recurrence_is_bounded_by_the_modulus() {
    let ranges = ranges_under_ladder(vec![6, -6], modular_recurrence(7));
    assert_eq!(ranges.get(&table()), Some(&Interval::range(0, 6)));
}

/// The ladder holds only `3`, and `(3 + 3) % 7` is `6`: the proposal is refused,
/// and the cells keep what the first pass joined, the symmetric remainder range.
#[test]
fn test_element_ranges_recurrence_that_outgrows_every_proposal_keeps_the_first_pass_join() {
    let ranges = ranges_under_ladder(vec![3, -3], modular_recurrence(7));
    assert_eq!(ranges.get(&table()), Some(&Interval::range(-6, 6)));
}

#[test]
fn test_element_ranges_self_reading_table_with_an_empty_ladder_keeps_the_first_pass_join() {
    let ranges = ranges_under_ladder(Vec::new(), modular_recurrence(7));
    assert_eq!(ranges.get(&table()), Some(&Interval::range(-6, 6)));
}

/// `table[3] = table[1] + 1`: every proposal is climbed out of by the next store.
#[test]
fn test_element_ranges_climbing_recurrence_is_inductive_at_no_proposal() {
    let climb = store(3, arith(ArithOp::Add, table_cell(1), lit(HirType::I32, 1)));
    let ranges = ranges_under_ladder(vec![100, -100], vec![declare_zeroed_i32_table(), climb]);
    assert!(ranges.is_empty());
}

/// The sum of two cells of `[0, 2^30 - 1]` is at most `2^31 - 2`: it cannot wrap
/// an `i32`, so the non-negative proposal stands.
#[test]
fn test_element_ranges_recurrence_whose_sum_just_fits_the_cell_type_keeps_the_nonnegative_form() {
    let m = (1 << 30) - 1;
    let ranges = ranges_under_ladder(vec![m, -m], modular_recurrence(m + 1));
    assert_eq!(ranges.get(&table()), Some(&Interval::range(0, m)));
}

/// With the proposal `[0, 2^30]` the sum reaches `2^31`, one past `i32::MAX`, and
/// wraps negative: the non-negative form is refused and only the symmetric one —
/// a signed remainder is below the modulus in magnitude whatever it divides — is
/// kept.
#[test]
fn test_element_ranges_recurrence_whose_sum_can_wrap_keeps_only_the_symmetric_form() {
    let m = 1 << 30;
    let ranges = ranges_under_ladder(vec![m, -m], modular_recurrence(m + 1));
    assert_eq!(ranges.get(&table()), Some(&Interval::range(-m, m)));
}

/// A cell that starts at `-1` is outside `[0, 6]` before any store runs.
#[test]
fn test_element_ranges_negative_initial_cells_refuse_the_nonnegative_proposal() {
    let negative_fill = node(
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::ArrayRepeat {
            value: Box::new(lit(HirType::I32, -1)),
            count: Box::new(lit(HirType::I64, i128::from(LEN))),
            fill_elision: FillElision::Written,
            strategy: Default::default(),
            fill_byte: None,
            headered: false,
            count_proof: Default::default(),
            data_init: Default::default(),
        },
    );
    let decl = declare(table(), array_of(HirType::I32, LEN), Some(negative_fill));
    let ranges = ranges_under_ladder(vec![6, -6], vec![decl, modular_recurrence_store(7)]);
    assert_eq!(ranges.get(&table()), Some(&Interval::range(-6, 6)));
}

/// A table handed to a callee is rewritten behind the analysis's back, so no
/// proposal can be checked against its stores.
#[test]
fn test_element_ranges_self_reading_table_handed_to_a_call_is_unsealed() {
    let mut stmts = modular_recurrence(7);
    stmts.push(call_with(table_ref()));
    assert!(ranges_under_ladder(vec![6, -6], stmts).is_empty());
}

/// `table[2] += 1` writes a value that depends on the old cell and cannot be
/// joined, so it unseals the table whatever the recurrence says.
#[test]
fn test_element_ranges_self_reading_table_with_a_compound_update_is_unsealed() {
    let update = expression(node(
        HirType::I32,
        HirExprKind::Compound(HirCompoundExpr {
            exactness: Default::default(),
            op: CompoundOp::Arith(ArithOp::Add),
            target: cell_target(2),
            value: Box::new(lit(HirType::I32, 1)),
        }),
    ));
    let mut stmts = modular_recurrence(7);
    stmts.push(update);
    assert!(ranges_under_ladder(vec![6, -6], stmts).is_empty());
}

/// The hypothesis is lent to the check and taken back: a later evaluation of the
/// same context starts from no element ranges.
#[test]
fn test_element_ranges_leaves_the_context_without_element_ranges() {
    let ctx = RangeCtx {
        widen_thresholds: vec![6, -6],
        ..RangeCtx::for_test(Default::default())
    };
    let ranges = element_ranges(&ctx, &body(modular_recurrence(7)));
    assert_eq!(ranges.get(&table()), Some(&Interval::range(0, 6)));
    assert!(ctx.element_ranges.borrow().is_empty());
}

#[test]
fn test_run_index_through_a_self_reading_modular_table_elides_the_guard() {
    let f = count_through_table(modular_recurrence(4));
    assert_eq!(
        policy_of_counts_access(program_of(f)),
        BoundsCheckPolicy::Elided
    );
}

/// The modulus is one past the four bins, so a cell can name bin `4`.
#[test]
fn test_run_index_through_a_self_reading_modular_table_past_the_array_keeps_the_guard() {
    let f = count_through_table(modular_recurrence(5));
    assert_eq!(
        policy_of_counts_access(program_of(f)),
        BoundsCheckPolicy::Checked
    );
}

const COUNTER: u32 = 5;
const COUNTER_END: i128 = 5;

/// `for counter of 0..COUNTER_END { body }`
fn counter_loop(body_stmts: Vec<HirStmt>) -> HirStmt {
    use axle_hir::expr::HirRangeBinary;
    use axle_hir::stmt::{HirForOfStmt, HirForPattern};
    use axle_hir_core::verdict::RangeSignedness;

    stmt(HirStmtKind::ForOf(HirForOfStmt {
        pattern: HirForPattern::Identifier(LocalId::new(COUNTER)),
        iterable: node(
            HirType::I32,
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive: false,
                lo: Box::new(lit(HirType::I32, 0)),
                hi: Box::new(lit(HirType::I32, COUNTER_END)),
                signedness: RangeSignedness::MixedSigned,
            }),
        ),
        body: body(body_stmts),
        bounds_prechecks: Vec::new(),
        has_outer_continue: false,
        meta: Default::default(),
    }))
}

fn counter_read() -> HirExpr {
    local(LocalId::new(COUNTER), HirType::I32)
}

#[test]
fn test_element_ranges_store_of_a_loop_counter_is_the_counter_range() {
    let ranges = ranges_of(vec![
        declare_zeroed_i32_table(),
        counter_loop(vec![store(1, counter_read())]),
    ]);
    assert_eq!(
        ranges.get(&table()),
        Some(&Interval::range(0, COUNTER_END - 1))
    );
}

/// A body that steps the counter itself breaks the loop-control range, so the
/// store holds nothing the table can bound.
#[test]
fn test_element_ranges_store_of_a_counter_the_body_writes_stays_unbounded() {
    let bump = expression(node(
        HirType::I32,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(COUNTER)),
            value: Box::new(lit(HirType::I32, 100)),
        }),
    ));
    let ranges = ranges_of(vec![
        declare_zeroed_i32_table(),
        counter_loop(vec![bump, store(1, counter_read())]),
    ]);
    assert_eq!(ranges.get(&table()), None);
}

/// The same value stored outside the loop sees no counter.
#[test]
fn test_element_ranges_store_of_a_counter_outside_its_loop_stays_unbounded() {
    let ranges = ranges_of(vec![
        declare_zeroed_i32_table(),
        counter_loop(vec![]),
        store(1, counter_read()),
    ]);
    assert_eq!(ranges.get(&table()), None);
}

fn new_array(data_init: axle_common::DataInit) -> HirExpr {
    use axle_hir::expr::HirNewArray;

    node(
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::NewArray(HirNewArray {
            elem: HirType::I32,
            count: Box::new(lit(HirType::I64, i128::from(LEN))),
            strategy: Default::default(),
            count_proof: Default::default(),
            data_init,
            supersedes: None,
            confinement: Default::default(),
        }),
    )
}

fn declare_new_table(data_init: axle_common::DataInit) -> HirStmt {
    declare(
        table(),
        HirType::HeapOwned(Box::new(HirType::I32)),
        Some(new_array(data_init)),
    )
}

/// A zeroed `new T[n]` holds `0` in every cell until a store replaces it.
#[test]
fn test_element_ranges_zeroed_new_array_joins_zero_with_its_stores() {
    let ranges = ranges_of(vec![
        declare_new_table(axle_common::DataInit::Zeroed),
        store(1, lit(HirType::I32, 9)),
    ]);
    assert_eq!(ranges.get(&table()), Some(&Interval::range(0, 9)));
}

/// An unzeroed buffer is read only after it is written, so the zero it was not
/// given is no part of the join.
#[test]
fn test_element_ranges_unzeroed_new_array_is_its_stores_alone() {
    let ranges = ranges_of(vec![
        declare_new_table(axle_common::DataInit::Unzeroed),
        store(1, lit(HirType::I32, 9)),
    ]);
    assert_eq!(ranges.get(&table()), Some(&Interval::constant(9)));
}

#[test]
fn test_element_ranges_new_array_that_supersedes_a_buffer_is_not_a_table() {
    use axle_hir::expr::{HirExprKind as Kind, HirReallocSource};
    use axle_hir_core::verdict::CopyBounds;

    let mut buffer = new_array(axle_common::DataInit::Zeroed);
    if let Kind::NewArray(new) = &mut buffer.kind {
        new.supersedes = Some(Box::new(HirReallocSource {
            old: Box::new(local(other(), HirType::HeapOwned(Box::new(HirType::I32)))),
            preserved: Box::new(lit(HirType::I64, 0)),
            copy_bounds: CopyBounds::Proven,
        }));
    }
    let ranges = ranges_of(vec![
        declare(
            table(),
            HirType::HeapOwned(Box::new(HirType::I32)),
            Some(buffer),
        ),
        store(1, lit(HirType::I32, 9)),
    ]);
    assert_eq!(ranges.get(&table()), None);
}
