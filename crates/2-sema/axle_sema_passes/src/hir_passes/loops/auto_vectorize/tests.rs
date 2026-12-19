//! The pass end to end over hand-built loops: what it rewrites, what it leaves,
//! and the one reason the journal files for each.
//!
//! The engine's own cases live beside it in `axle_sema_kernel`; these hold the two
//! doors to it — that a HIR loop is described as what it computes, and that the
//! plan comes back as the loop it names.

use std::collections::{BTreeMap, BTreeSet};

use axle_common::{DataInit, Mutability, SimdCapabilities, VectorizeHint};
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId};
use axle_hir_core::ops::{ArithOp, BitOp, CastKind, CmpOp, UnaryOp};
use axle_hir_core::stamp::Stamped;
use axle_hir_core::ty::{ArraySize, HirType, ScalarSignedness};
use axle_hir_core::vector::VectorOp;
use axle_hir_core::verdict::{
    AccessBytes, ArithFit, ArithOverflow, ArrayCountCheck, ArrayCountProof, BoundsCheckPolicy,
    FpMode, HirAllocStrategy, HirLenSource, IndexSignedness, OverflowSafety, RangeSignedness,
};

use axle_hir::expr::{
    HirArithBinary, HirAssignExpr, HirBitBinary, HirCallTarget, HirCastExpr, HirCmpBinary,
    HirConditional, HirExpr, HirExprKind, HirIndexExpr, HirLValue, HirMatch, HirMatchArm,
    HirNewArray, HirRangeBinary, HirUnaryExpr,
};
use axle_hir::pattern::HirPattern;
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{
    HirBlock, HirElse, HirForOfStmt, HirForPattern, HirIfStmt, HirStmt, HirStmtKind,
    HirVariableDecl,
};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_decisions::{recorder, Blocker, Decision, Outcome};
use axle_sema_kernel::pass::Changed;

use super::run;

const INDUCTION: u32 = 0;
const ACCUMULATOR: u32 = 5;
const SOURCE: u32 = 10;
const OTHER_SOURCE: u32 = 11;
const DESTINATION: u32 = 12;
const BOUND: u32 = 20;
const LONG_ENOUGH: i128 = 64;

fn span() -> Span {
    Span::dummy()
}

fn node(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), span(), ty, kind)
}

fn local(id: u32, ty: HirType) -> HirExpr {
    node(ty, HirExprKind::Local(LocalId::new(id)))
}

fn int(value: i128) -> HirExpr {
    node(HirType::I32, HirExprKind::IntLiteral(value))
}

fn array(id: u32, elem: HirType) -> HirExpr {
    let ty = HirType::Array {
        elem: Box::new(elem),
        size: ArraySize::Dynamic,
    };
    node(ty, HirExprKind::Local(LocalId::new(id)))
}

fn load(buffer: u32, elem: HirType) -> HirExpr {
    node(
        elem.clone(),
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(array(buffer, elem)),
            idx: Box::new(local(INDUCTION, HirType::I32)),
            idx_signedness: IndexSignedness::default(),
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }),
    )
}

fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr, ty: HirType) -> HirExpr {
    node(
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

fn compare(op: CmpOp, lhs: HirExpr, rhs: HirExpr, operand: HirType) -> HirExpr {
    node(
        HirType::Bool,
        HirExprKind::CmpBinary(HirCmpBinary {
            signedness: ScalarSignedness::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: operand,
        }),
    )
}

fn statement(kind: HirStmtKind) -> HirStmt {
    HirStmt::new(kind, span())
}

fn assignment(target: HirLValue, value: HirExpr) -> HirStmt {
    let assign = node(
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target,
            value: Box::new(value),
        }),
    );
    statement(HirStmtKind::Expression(assign))
}

fn store(buffer: u32, elem: HirType, value: HirExpr) -> HirStmt {
    let target = HirLValue::Index {
        receiver: Box::new(array(buffer, elem)),
        idx: Box::new(local(INDUCTION, HirType::I32)),
        idx_signedness: IndexSignedness::default(),
        check: Stamped::conservative(BoundsCheckPolicy::Checked),
        len_source: HirLenSource::Unknown,
        bytes: AccessBytes::default(),
    };
    assignment(target, value)
}

fn fold(op: ArithOp, elem: HirType, operand: HirExpr) -> HirStmt {
    let value = arith(op, local(ACCUMULATOR, elem.clone()), operand, elem);
    assignment(HirLValue::Local(LocalId::new(ACCUMULATOR)), value)
}

/// `for (i of 0..hi) { body }` with the iterable marked so a record can name it.
fn counted(hi: HirExpr, body: Vec<HirStmt>) -> HirStmt {
    let range = HirRangeBinary {
        inclusive: false,
        lo: Box::new(int(0)),
        hi: Box::new(hi),
        signedness: RangeSignedness::default(),
    };
    let iterable = node(
        HirType::Range(Box::new(HirType::I32)),
        HirExprKind::RangeBinary(range),
    );
    statement(HirStmtKind::ForOf(HirForOfStmt {
        pattern: HirForPattern::Identifier(LocalId::new(INDUCTION)),
        iterable,
        body: HirBlock::new(body, span()),
        bounds_prechecks: Vec::new(),
        has_outer_continue: false,
        meta: Default::default(),
    }))
}

/// What the pass did to a one-function program.
struct Rewritten {
    program: HirProgram,
    changed: Changed,
    journal: Vec<Decision>,
}

fn rewrite(statements: Vec<HirStmt>, fp_mode: FpMode) -> Rewritten {
    rewrite_granted(statements, fp_mode, BTreeMap::new())
}

/// [`rewrite`] over a function whose caller grants the array parameters in
/// `grants` the element counts they name.
fn rewrite_granted(
    statements: Vec<HirStmt>,
    fp_mode: FpMode,
    grants: BTreeMap<ParamId, u64>,
) -> Rewritten {
    let mut program = HirProgram::new();
    program.push_function(HirFunction {
        id: FunctionId::new(0),
        name: "main".into(),
        body: HirBlock::new(statements, span()),
        span: span(),
        fp_mode,
        entry_buffer_counts: grants,
        ..Default::default()
    });
    let recording = recorder().expect("a fresh thread is not recording");
    let changed = run(&mut program, SimdCapabilities::baseline());
    let journal = recording
        .take()
        .into_iter()
        .filter(|decision| decision.pass == "auto_vectorize")
        .collect();
    Rewritten {
        program,
        changed,
        journal,
    }
}

fn declined(outcome: &Rewritten) -> (Blocker, &str) {
    let [decision] = outcome.journal.as_slice() else {
        panic!("one verdict per loop: {:?}", outcome.journal);
    };
    if let Outcome::Declined(blocker) = &decision.outcome {
        return (*blocker, decision.detail.as_str());
    }
    panic!("expected a refusal, got {decision:?}");
}

/// Counts the vector builtin calls and `for` loops the pass built.
#[derive(Default)]
struct Shapes {
    calls: Vec<VectorOp>,
    for_loops: usize,
    for_ofs: usize,
}

impl HirVisit for Shapes {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(stmt.kind, HirStmtKind::ForLoop(_)) {
            self.for_loops += 1;
        }
        if matches!(stmt.kind, HirStmtKind::ForOf(_)) {
            self.for_ofs += 1;
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            if let HirCallTarget::VectorBuiltin { op, .. } = call.target {
                self.calls.push(op);
            }
        }
        walk_hir_expr(self, expr);
    }
}

fn shapes(outcome: &Rewritten) -> Shapes {
    let mut found = Shapes::default();
    found.visit_block(&outcome.program.functions[0].body);
    found
}

fn vectorised(outcome: &Rewritten) -> bool {
    outcome.changed == Changed::Yes
}

// ── element-wise stores ───────────────────────────────────────────────────

fn zip_sum() -> Vec<HirStmt> {
    let sum = arith(
        ArithOp::Add,
        load(SOURCE, HirType::I32),
        load(OTHER_SOURCE, HirType::I32),
        HirType::I32,
    );
    vec![counted(
        local(BOUND, HirType::I32),
        vec![store(DESTINATION, HirType::I32, sum)],
    )]
}

#[test]
fn test_run_rewrites_a_zip_map_into_a_vector_loop_and_a_scalar_remainder() {
    let outcome = rewrite(zip_sum(), FpMode::default());
    assert!(vectorised(&outcome));
    let found = shapes(&outcome);
    assert_eq!(found.for_loops, 1, "the vector main loop");
    assert_eq!(found.for_ofs, 1, "the scalar remainder");
    assert!(found.calls.contains(&VectorOp::Store));
    assert_eq!(
        found
            .calls
            .iter()
            .filter(|op| **op == VectorOp::Load)
            .count(),
        2
    );
}

/// The exclusive end each restated guard of the pass's `for` loops is checked
/// against.
#[derive(Default)]
struct GuardEnds {
    limits: Vec<HirExpr>,
}

impl HirVisit for GuardEnds {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::ForLoop(looped) = &stmt.kind {
            for precheck in &looped.bounds_prechecks {
                self.limits
                    .extend(precheck.levels.iter().map(|level| level.limit.clone()));
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

/// `d[i] = a[i]` where the read is guarded: the vector loop owes one guard, and
/// it is stated over the range's own end, a bound a later analysis can relate to
/// the buffer's length — not over the aligned end of the vector span.
#[test]
fn test_run_states_the_restated_guard_over_the_ranges_own_end() {
    let mut read = load(SOURCE, HirType::I32);
    let HirExprKind::Index(index) = &mut read.kind else {
        panic!("the fixture builds an index read");
    };
    index.len_source = HirLenSource::Header;
    let body = vec![counted(
        local(BOUND, HirType::I32),
        vec![store(DESTINATION, HirType::I32, read)],
    )];
    let outcome = rewrite(body, FpMode::default());
    assert!(vectorised(&outcome));
    let mut ends = GuardEnds::default();
    ends.visit_block(&outcome.program.functions[0].body);
    let [limit] = ends.limits.as_slice() else {
        panic!("one guard on the one guarded read: {:?}", ends.limits.len());
    };
    assert_eq!(limit.reads_local(), Some(LocalId::new(BOUND)));
}

/// The parameter the guarded read of [`read_of_a_parameter`] goes through.
const GRANTED_PARAMETER: u32 = 0;

/// The elements a caller grants [`GRANTED_PARAMETER`] when it grants enough.
const GRANTED_COUNT: u64 = 64;

/// `d[i] = p[i]` over `0..64` where `p` is a parameter and the read is guarded.
fn read_of_a_parameter() -> Vec<HirStmt> {
    let mut read = load(SOURCE, HirType::I32);
    let HirExprKind::Index(index) = &mut read.kind else {
        panic!("the fixture builds an index read");
    };
    index.len_source = HirLenSource::Header;
    index.receiver.kind = HirExprKind::Param(ParamId::new(GRANTED_PARAMETER));
    vec![counted(
        int(LONG_ENOUGH),
        vec![store(DESTINATION, HirType::I32, read)],
    )]
}

fn restated_guards(outcome: &Rewritten) -> usize {
    let mut ends = GuardEnds::default();
    ends.visit_block(&outcome.program.functions[0].body);
    ends.limits.len()
}

/// The caller of a split-off function hands it a buffer of known size, so the
/// guard the read owed at `0..64` is covered by that size and the vector loop
/// owes none; the same read with nothing granted still owes it.
#[test]
fn test_run_drops_the_guard_a_granted_parameter_count_covers() {
    let grants = BTreeMap::from([(ParamId::new(GRANTED_PARAMETER), GRANTED_COUNT)]);
    let granted = rewrite_granted(read_of_a_parameter(), FpMode::default(), grants);
    assert!(vectorised(&granted));
    assert_eq!(restated_guards(&granted), 0);

    let ungranted = rewrite(read_of_a_parameter(), FpMode::default());
    assert!(vectorised(&ungranted));
    assert_eq!(restated_guards(&ungranted), 1, "the control owes its guard");
}

/// One element short of the span: the grant covers less than the loop reads, so
/// the guard stays.
#[test]
fn test_run_keeps_the_guard_a_short_grant_does_not_cover() {
    let grants = BTreeMap::from([(ParamId::new(GRANTED_PARAMETER), GRANTED_COUNT - 1)]);
    let short = rewrite_granted(read_of_a_parameter(), FpMode::default(), grants);
    assert!(vectorised(&short));
    assert_eq!(restated_guards(&short), 1);
}

#[test]
fn test_run_leaves_a_body_with_a_second_unrecognised_statement_scalar() {
    let mut body = zip_sum();
    let HirStmtKind::ForOf(for_of) = &mut body[0].kind else {
        panic!("the fixture builds a `for … of`");
    };
    for_of.body.stmts.push(statement(HirStmtKind::Break));
    let outcome = rewrite(body, FpMode::default());
    assert!(!vectorised(&outcome));
    let (blocker, detail) = declined(&outcome);
    assert_eq!(blocker, Blocker::LoopShapeNotVectorisable);
    assert!(detail.contains("statement"), "{detail}");
}

/// `zip_sum` with `hint` on its loop.
fn hinted_zip_sum(hint: VectorizeHint) -> Vec<HirStmt> {
    let mut body = zip_sum();
    let HirStmtKind::ForOf(for_of) = &mut body[0].kind else {
        panic!("the fixture builds a `for … of`");
    };
    for_of.meta.vectorize_hint = Some(hint);
    body
}

#[test]
fn test_run_leaves_a_loop_marked_vectorize_disable_scalar() {
    let outcome = rewrite(hinted_zip_sum(VectorizeHint::Disable), FpMode::default());
    assert!(!vectorised(&outcome));
    let (blocker, detail) = declined(&outcome);
    assert_eq!(blocker, Blocker::LoopShapeNotVectorisable);
    assert!(detail.contains("@vectorize(disable)"), "{detail}");
    assert!(matches!(
        outcome.program.functions[0].body.stmts[0].kind,
        HirStmtKind::ForOf(_)
    ));
}

#[test]
fn test_run_still_vectorises_a_loop_marked_vectorize_enable() {
    let outcome = rewrite(hinted_zip_sum(VectorizeHint::Enable), FpMode::default());
    assert!(vectorised(&outcome));
}

#[test]
fn test_run_leaves_a_value_use_of_the_induction_scalar() {
    let body = vec![counted(
        int(LONG_ENOUGH),
        vec![store(
            DESTINATION,
            HirType::I32,
            local(INDUCTION, HirType::I32),
        )],
    )];
    let outcome = rewrite(body, FpMode::default());
    assert!(!vectorised(&outcome));
    assert!(declined(&outcome).1.contains("induction"));
}

#[test]
fn test_run_leaves_a_load_through_another_index_scalar() {
    let foreign = node(
        HirType::I32,
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(array(SOURCE, HirType::I32)),
            idx: Box::new(local(7, HirType::I32)),
            idx_signedness: IndexSignedness::default(),
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }),
    );
    let body = vec![counted(
        int(LONG_ENOUGH),
        vec![store(DESTINATION, HirType::I32, foreign)],
    )];
    assert!(!vectorised(&rewrite(body, FpMode::default())));
}

#[test]
fn test_run_leaves_a_constant_trip_below_the_floor_scalar() {
    let sum = arith(
        ArithOp::Add,
        load(SOURCE, HirType::I32),
        int(1),
        HirType::I32,
    );
    let body = vec![counted(int(3), vec![store(DESTINATION, HirType::I32, sum)])];
    let outcome = rewrite(body, FpMode::default());
    assert_eq!(declined(&outcome).0, Blocker::TripCountBelowVectorFloor);
}

#[test]
fn test_run_vectorises_a_division_by_a_safe_literal_only() {
    let divide = |divisor: HirExpr| {
        let quotient = arith(
            ArithOp::Div,
            load(SOURCE, HirType::I32),
            divisor,
            HirType::I32,
        );
        vec![counted(
            local(BOUND, HirType::I32),
            vec![store(DESTINATION, HirType::I32, quotient)],
        )]
    };
    assert!(vectorised(&rewrite(divide(int(8)), FpMode::default())));
    assert!(!vectorised(&rewrite(divide(int(0)), FpMode::default())));
    assert!(!vectorised(&rewrite(divide(int(-1)), FpMode::default())));
    let runtime = local(7, HirType::I32);
    assert!(!vectorised(&rewrite(divide(runtime), FpMode::default())));
}

fn negate(operand: HirExpr, ty: HirType) -> HirExpr {
    node(
        ty,
        HirExprKind::Unary(HirUnaryExpr {
            op: UnaryOp::Neg,
            operand: Box::new(operand),
            exactness: Default::default(),
        }),
    )
}

#[test]
fn test_run_vectorises_integer_and_float_negation() {
    let integer = vec![counted(
        local(BOUND, HirType::I32),
        vec![store(
            DESTINATION,
            HirType::I32,
            negate(load(SOURCE, HirType::I32), HirType::I32),
        )],
    )];
    assert!(vectorised(&rewrite(integer, FpMode::default())));
    let float = vec![counted(
        local(BOUND, HirType::I32),
        vec![store(
            DESTINATION,
            HirType::F32,
            negate(load(SOURCE, HirType::F32), HirType::F32),
        )],
    )];
    assert!(vectorised(&rewrite(float, FpMode::default())));
}

fn shift(op: BitOp, lhs: HirExpr, count: HirExpr, ty: HirType) -> HirExpr {
    node(
        ty,
        HirExprKind::BitBinary(HirBitBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(count),
            signedness: ScalarSignedness::default(),
        }),
    )
}

fn shifted_store(op: BitOp, count: HirExpr) -> Vec<HirStmt> {
    vec![counted(
        local(BOUND, HirType::I32),
        vec![store(
            DESTINATION,
            HirType::I32,
            shift(op, load(SOURCE, HirType::I32), count, HirType::I32),
        )],
    )]
}

#[test]
fn test_run_vectorises_every_shift_by_a_literal_count() {
    for op in [BitOp::Shl, BitOp::Shr, BitOp::Ushr] {
        let outcome = rewrite(shifted_store(op, int(3)), FpMode::default());
        assert!(vectorised(&outcome), "{op:?} by a literal must vectorise");
    }
}

#[test]
fn test_run_vectorises_a_shift_by_a_loop_invariant_count() {
    let outcome = rewrite(
        shifted_store(BitOp::Shr, local(ACCUMULATOR, HirType::I32)),
        FpMode::default(),
    );
    assert!(vectorised(&outcome));
}

#[test]
fn test_run_leaves_a_shift_by_a_loaded_count_scalar() {
    let outcome = rewrite(
        shifted_store(BitOp::Shl, load(OTHER_SOURCE, HirType::I32)),
        FpMode::default(),
    );
    assert!(!vectorised(&outcome));
    assert_eq!(declined(&outcome).0, Blocker::LoopShapeNotVectorisable);
}

fn remainder_store(divisor: HirExpr) -> Vec<HirStmt> {
    vec![counted(
        local(BOUND, HirType::I32),
        vec![store(
            DESTINATION,
            HirType::I32,
            arith(
                ArithOp::Mod,
                load(SOURCE, HirType::I32),
                divisor,
                HirType::I32,
            ),
        )],
    )]
}

#[test]
fn test_run_vectorises_a_remainder_by_a_safe_literal() {
    let outcome = rewrite(remainder_store(int(8)), FpMode::default());
    assert!(vectorised(&outcome));
    assert!(shapes(&outcome).for_ofs + shapes(&outcome).for_loops > 0);
}

/// What the front end writes for `(s[i] % 3) as i8`: the language computes the
/// remainder in `i32`, so the `i8` load reaches it through no cast node, and the
/// cast back is a truncation.
fn promoted_remainder_store(narrow: HirType, cast_back: CastKind) -> Vec<HirStmt> {
    let remainder = arith(
        ArithOp::Mod,
        load(SOURCE, narrow.clone()),
        int(3),
        HirType::I32,
    );
    let stored = node(
        narrow.clone(),
        HirExprKind::Cast(HirCastExpr {
            expr: Box::new(remainder),
            to: narrow.clone(),
            kind: cast_back,
            narrowing_fit: Stamped::default(),
            signedness: ScalarSignedness::default(),
        }),
    );
    vec![counted(
        local(BOUND, HirType::I32),
        vec![store(DESTINATION, narrow, stored)],
    )]
}

#[test]
fn test_run_vectorises_a_remainder_over_a_narrow_operand_promoted_by_the_language() {
    for narrow in [HirType::I8, HirType::U8, HirType::I16, HirType::U16] {
        let outcome = rewrite(
            promoted_remainder_store(narrow.clone(), CastKind::IntTruncation),
            FpMode::default(),
        );
        assert!(vectorised(&outcome), "{narrow:?}");
    }
}

/// A cast to the operand's own type is the operand itself.
#[test]
fn test_run_reads_through_a_cast_to_the_same_type() {
    for ty in [HirType::I32, HirType::U8, HirType::I64] {
        let outcome = rewrite(
            converted_store(CastKind::Reinterpret, ty.clone(), ty.clone()),
            FpMode::default(),
        );
        assert!(vectorised(&outcome), "{ty:?}");
    }
}

#[test]
fn test_run_leaves_a_remainder_by_zero_or_minus_one_scalar() {
    for divisor in [0, -1] {
        let outcome = rewrite(remainder_store(int(divisor)), FpMode::default());
        assert!(!vectorised(&outcome), "divisor {divisor}");
    }
}

#[test]
fn test_run_leaves_a_remainder_by_a_loaded_divisor_scalar() {
    let outcome = rewrite(
        remainder_store(load(OTHER_SOURCE, HirType::I32)),
        FpMode::default(),
    );
    assert!(!vectorised(&outcome));
}

fn converted_store(kind: CastKind, from: HirType, to: HirType) -> Vec<HirStmt> {
    let converted = node(
        to.clone(),
        HirExprKind::Cast(HirCastExpr {
            expr: Box::new(load(SOURCE, from)),
            to: to.clone(),
            kind,
            narrowing_fit: Stamped::default(),
            signedness: ScalarSignedness::default(),
        }),
    );
    vec![counted(
        local(BOUND, HirType::I32),
        vec![store(DESTINATION, to, converted)],
    )]
}

#[test]
fn test_run_vectorises_every_conversion_that_has_a_packed_form() {
    for (kind, from, to) in [
        (CastKind::IntToFloat, HirType::I32, HirType::F32),
        (CastKind::IntToFloat, HirType::U8, HirType::F32),
        (CastKind::IntToFloat, HirType::I16, HirType::F64),
        (CastKind::FloatWidening, HirType::F32, HirType::F64),
        (CastKind::FloatTruncation, HirType::F64, HirType::F32),
    ] {
        let outcome = rewrite(
            converted_store(kind, from.clone(), to.clone()),
            FpMode::default(),
        );
        assert!(vectorised(&outcome), "{kind:?} {from:?} -> {to:?}");
        assert!(
            shapes(&outcome)
                .calls
                .iter()
                .any(|call| matches!(call, VectorOp::Convert { .. })),
            "{kind:?} {from:?} -> {to:?} is a lane conversion"
        );
    }
}

/// The scalar `as` into an integer saturates, which no packed instruction
/// does; a 64-bit integer has no packed conversion to a float. Each stays a
/// scalar loop rather than gaining a vector prologue and nothing else.
#[test]
fn test_run_leaves_a_conversion_without_a_packed_form_scalar() {
    for (kind, from, to) in [
        (CastKind::FloatToInt, HirType::F32, HirType::I32),
        (CastKind::FloatToInt, HirType::F64, HirType::U8),
        (CastKind::IntToFloat, HirType::I64, HirType::F64),
        (CastKind::IntToFloat, HirType::U32, HirType::F32),
    ] {
        let outcome = rewrite(
            converted_store(kind, from.clone(), to.clone()),
            FpMode::default(),
        );
        assert!(!vectorised(&outcome), "{kind:?} {from:?} -> {to:?}");
    }
}

/// A conversion that traps or answers a nullable has no lane form.
#[test]
fn test_run_leaves_a_checked_or_fallible_narrowing_scalar() {
    for (kind, to) in [
        (CastKind::CheckedIntNarrowing, HirType::I8),
        (
            CastKind::FallibleFloatToInt,
            HirType::Nullable(Box::new(HirType::I32)),
        ),
    ] {
        let from = match kind {
            CastKind::FallibleFloatToInt => HirType::F32,
            _ => HirType::I32,
        };
        let outcome = rewrite(converted_store(kind, from, to), FpMode::default());
        assert!(!vectorised(&outcome), "{kind:?}");
    }
}

// ── temporaries and selects ───────────────────────────────────────────────

#[test]
fn test_run_vectorises_a_body_that_binds_a_temporary() {
    let declaration = statement(HirStmtKind::VariableDecl(HirVariableDecl {
        local: LocalId::new(30),
        name: "t".into(),
        ty: HirType::I32,
        init: Some(load(SOURCE, HirType::I32)),
        mutability: Mutability::Mutable,
    }));
    let doubled = arith(
        ArithOp::Add,
        local(30, HirType::I32),
        local(30, HirType::I32),
        HirType::I32,
    );
    let body = vec![counted(
        local(BOUND, HirType::I32),
        vec![declaration, store(DESTINATION, HirType::I32, doubled)],
    )];
    let outcome = rewrite(body, FpMode::default());
    assert!(vectorised(&outcome));
    assert!(shapes(&outcome).calls.contains(&VectorOp::Store));
}

fn ternary(condition: HirExpr, taken: HirExpr, otherwise: HirExpr, ty: HirType) -> HirExpr {
    node(
        ty,
        HirExprKind::Ternary(HirConditional {
            cond: Box::new(condition),
            then_expr: Box::new(taken),
            else_expr: Box::new(otherwise),
        }),
    )
}

/// `d[i] = a[i] > b[i] ? a[i] : b[i]`.
#[test]
fn test_run_turns_a_ternary_store_into_a_lane_select() {
    let wins = compare(
        CmpOp::Greater,
        load(SOURCE, HirType::I32),
        load(OTHER_SOURCE, HirType::I32),
        HirType::I32,
    );
    let chosen = ternary(
        wins,
        load(SOURCE, HirType::I32),
        load(OTHER_SOURCE, HirType::I32),
        HirType::I32,
    );
    let body = vec![counted(
        local(BOUND, HirType::I32),
        vec![store(DESTINATION, HirType::I32, chosen)],
    )];
    let outcome = rewrite(body, FpMode::default());
    assert!(vectorised(&outcome));
    let calls = shapes(&outcome).calls;
    assert!(calls.contains(&VectorOp::Select));
    assert!(calls.contains(&VectorOp::Gt));
}

/// `d[i] = a[i] < literal ? a[i] : b[i]` over `elem` lanes. Sema types a
/// literal that fits as the operand it is compared with, so `literal` and the
/// comparison's unified type are `elem` — the shape the front end produces.
fn selected_beside_literal(elem: HirType, literal: HirExpr, unified: HirType) -> Vec<HirStmt> {
    let below = compare(CmpOp::Less, load(SOURCE, elem.clone()), literal, unified);
    let chosen = ternary(
        below,
        load(SOURCE, elem.clone()),
        local(ACCUMULATOR, elem.clone()),
        elem.clone(),
    );
    vec![counted(
        local(BOUND, HirType::I32),
        vec![store(DESTINATION, elem, chosen)],
    )]
}

fn literal_of(ty: HirType, value: i128) -> HirExpr {
    node(ty, HirExprKind::IntLiteral(value))
}

#[test]
fn test_run_vectorises_a_comparison_against_a_literal_of_the_lane_type() {
    for elem in [HirType::I8, HirType::I16, HirType::I64, HirType::U8] {
        let literal = literal_of(elem.clone(), 100);
        let outcome = rewrite(
            selected_beside_literal(elem.clone(), literal, elem.clone()),
            FpMode::default(),
        );
        assert!(vectorised(&outcome), "{elem:?} lanes against a literal");
    }
}

#[test]
fn test_run_vectorises_a_single_precision_comparison_against_an_f32_literal() {
    let literal = node(HirType::F32, HirExprKind::FloatLiteral(0.5));
    let outcome = rewrite(
        selected_beside_literal(HirType::F32, literal, HirType::F32),
        FpMode::default(),
    );
    assert!(vectorised(&outcome));
}

/// A literal left in another type than the lane (a value sema could not retype)
/// is a lane of its own: refused as mixing lanes rather than read as the lane's.
#[test]
fn test_run_refuses_a_comparison_whose_literal_is_in_another_lane() {
    let outcome = rewrite(
        selected_beside_literal(HirType::I8, literal_of(HirType::I32, 100), HirType::I32),
        FpMode::default(),
    );
    assert!(!vectorised(&outcome));
}

fn selected_by(op: CmpOp, elem: HirType) -> Vec<HirStmt> {
    let wins = compare(
        op,
        load(SOURCE, elem.clone()),
        local(ACCUMULATOR, elem.clone()),
        elem.clone(),
    );
    let chosen = ternary(
        wins,
        load(SOURCE, elem.clone()),
        local(ACCUMULATOR, elem.clone()),
        elem.clone(),
    );
    vec![counted(
        local(BOUND, HirType::I32),
        vec![store(DESTINATION, elem, chosen)],
    )]
}

/// An integer `<=` / `>=` is one comparison with the arms swapped.
#[test]
fn test_run_lowers_an_integer_non_strict_comparison_to_one_vector_comparison() {
    for (op, relation) in [
        (CmpOp::LessEq, VectorOp::Gt),
        (CmpOp::GreaterEq, VectorOp::Lt),
    ] {
        let outcome = rewrite(selected_by(op, HirType::I32), FpMode::default());
        let calls = shapes(&outcome).calls;
        assert!(vectorised(&outcome), "{op:?}");
        assert!(calls.contains(&relation), "{op:?} reads {relation:?}");
        assert!(!calls.contains(&VectorOp::Eq), "{op:?} needs no equality");
    }
}

/// A float `<=` keeps both halves: negating `>` would answer true on a NaN.
#[test]
fn test_run_keeps_both_halves_of_a_float_non_strict_comparison() {
    for (op, strict) in [
        (CmpOp::LessEq, VectorOp::Lt),
        (CmpOp::GreaterEq, VectorOp::Gt),
    ] {
        let outcome = rewrite(selected_by(op, HirType::F32), FpMode::default());
        let calls = shapes(&outcome).calls;
        assert!(vectorised(&outcome), "{op:?}");
        assert!(calls.contains(&strict), "{op:?}");
        assert!(calls.contains(&VectorOp::Eq), "{op:?} keeps its equality");
    }
}

/// `if (a[i] > 0) { d[i] = a[i]; } else { d[i] = 0; }`.
#[test]
fn test_run_turns_an_if_else_store_into_a_lane_select() {
    let positive = compare(
        CmpOp::Greater,
        load(SOURCE, HirType::I32),
        int(0),
        HirType::I32,
    );
    let branch = statement(HirStmtKind::If(HirIfStmt {
        condition: positive,
        then_block: HirBlock::new(
            vec![store(DESTINATION, HirType::I32, load(SOURCE, HirType::I32))],
            span(),
        ),
        else_arm: Some(HirElse::Block(HirBlock::new(
            vec![store(DESTINATION, HirType::I32, int(0))],
            span(),
        ))),
    }));
    let body = vec![counted(local(BOUND, HirType::I32), vec![branch])];
    let outcome = rewrite(body, FpMode::default());
    assert!(vectorised(&outcome));
    assert!(shapes(&outcome).calls.contains(&VectorOp::Select));
}

/// `if (a[i] > 0) { d[i] = a[i]; }` stores on some iterations only.
#[test]
fn test_run_leaves_a_store_with_no_else_scalar() {
    let positive = compare(
        CmpOp::Greater,
        load(SOURCE, HirType::I32),
        int(0),
        HirType::I32,
    );
    let branch = statement(HirStmtKind::If(HirIfStmt {
        condition: positive,
        then_block: HirBlock::new(
            vec![store(DESTINATION, HirType::I32, load(SOURCE, HirType::I32))],
            span(),
        ),
        else_arm: None,
    }));
    let body = vec![counted(local(BOUND, HirType::I32), vec![branch])];
    assert!(!vectorised(&rewrite(body, FpMode::default())));
}

// ── reductions ────────────────────────────────────────────────────────────

fn sum_of(elem: HirType) -> Vec<HirStmt> {
    vec![counted(
        int(LONG_ENOUGH),
        vec![fold(ArithOp::Add, elem.clone(), load(SOURCE, elem))],
    )]
}

#[test]
fn test_run_splits_an_integer_sum_across_independent_accumulators() {
    let outcome = rewrite(sum_of(HirType::I32), FpMode::default());
    assert!(vectorised(&outcome));
    let found = shapes(&outcome);
    assert_eq!(
        found.for_loops, 1,
        "64 iterations are whole chunks: no cleanup loop"
    );
    assert_eq!(found.for_ofs, 0, "and no scalar remainder");
    assert!(found.calls.contains(&VectorOp::Sum));
}

#[test]
fn test_run_keeps_the_cleanup_loop_when_whole_vectors_may_remain() {
    let body = vec![counted(
        local(BOUND, HirType::I32),
        vec![fold(ArithOp::Add, HirType::I32, load(SOURCE, HirType::I32))],
    )];
    let outcome = rewrite(body, FpMode::default());
    let found = shapes(&outcome);
    assert_eq!(
        found.for_loops, 2,
        "interleaved loop and single-vector cleanup"
    );
    assert_eq!(found.for_ofs, 1);
}

#[test]
fn test_run_reassociates_a_float_sum_only_under_fast() {
    assert!(!vectorised(&rewrite(
        sum_of(HirType::F32),
        FpMode::Contract
    )));
    assert!(!vectorised(&rewrite(sum_of(HirType::F32), FpMode::Strict)));
    assert!(vectorised(&rewrite(sum_of(HirType::F32), FpMode::Fast)));
}

#[test]
fn test_run_vectorises_the_integer_sum_under_every_float_contract() {
    for fp_mode in [FpMode::Strict, FpMode::Contract, FpMode::Fast] {
        assert!(
            vectorised(&rewrite(sum_of(HirType::I32), fp_mode)),
            "{fp_mode:?}"
        );
    }
}

#[test]
fn test_run_leaves_a_subtraction_fold_scalar() {
    let body = vec![counted(
        int(LONG_ENOUGH),
        vec![fold(ArithOp::Sub, HirType::I32, load(SOURCE, HirType::I32))],
    )];
    assert!(!vectorised(&rewrite(body, FpMode::default())));
}

/// `for (i of 0..n) { n = n + arr[i] }` — the accumulator is the upper bound.
#[test]
fn test_run_refuses_a_reduction_over_its_own_bound() {
    let body = vec![counted(
        local(ACCUMULATOR, HirType::I32),
        vec![fold(ArithOp::Add, HirType::I32, load(SOURCE, HirType::I32))],
    )];
    let outcome = rewrite(body, FpMode::default());
    assert!(!vectorised(&outcome));
    assert!(matches!(
        outcome.program.functions[0].body.stmts[0].kind,
        HirStmtKind::ForOf(_)
    ));
    assert_eq!(declined(&outcome).0, Blocker::BoundNotLoopInvariant);
}

/// `if (a[i] > m) { m = a[i]; }` is a running maximum.
#[test]
fn test_run_vectorises_a_running_maximum_written_as_an_if() {
    let running = compare(
        CmpOp::Greater,
        load(SOURCE, HirType::I32),
        local(ACCUMULATOR, HirType::I32),
        HirType::I32,
    );
    let update = assignment(
        HirLValue::Local(LocalId::new(ACCUMULATOR)),
        load(SOURCE, HirType::I32),
    );
    let branch = statement(HirStmtKind::If(HirIfStmt {
        condition: running,
        then_block: HirBlock::new(vec![update], span()),
        else_arm: None,
    }));
    let outcome = rewrite(
        vec![counted(int(LONG_ENOUGH), vec![branch])],
        FpMode::default(),
    );
    assert!(vectorised(&outcome));
    let calls = shapes(&outcome).calls;
    assert!(calls.contains(&VectorOp::LaneMax));
    assert!(calls.contains(&VectorOp::Max));
}

/// `m = a[i] < m ? a[i] : m` is a running minimum.
#[test]
fn test_run_vectorises_a_running_minimum_written_as_a_ternary() {
    let smaller = compare(
        CmpOp::Less,
        load(SOURCE, HirType::I32),
        local(ACCUMULATOR, HirType::I32),
        HirType::I32,
    );
    let chosen = ternary(
        smaller,
        load(SOURCE, HirType::I32),
        local(ACCUMULATOR, HirType::I32),
        HirType::I32,
    );
    let update = assignment(HirLValue::Local(LocalId::new(ACCUMULATOR)), chosen);
    let outcome = rewrite(
        vec![counted(int(LONG_ENOUGH), vec![update])],
        FpMode::default(),
    );
    assert!(vectorised(&outcome));
    assert!(shapes(&outcome).calls.contains(&VectorOp::LaneMin));
}

#[test]
fn test_run_leaves_a_reduction_whose_operand_reads_the_accumulator_scalar() {
    let doubled = arith(
        ArithOp::Add,
        load(SOURCE, HirType::I32),
        local(ACCUMULATOR, HirType::I32),
        HirType::I32,
    );
    let body = vec![counted(
        int(LONG_ENOUGH),
        vec![fold(ArithOp::Add, HirType::I32, doubled)],
    )];
    assert!(!vectorised(&rewrite(body, FpMode::default())));
}

#[test]
fn test_run_reports_no_change_without_a_vectorisable_loop() {
    let mut program = HirProgram::new();
    assert_eq!(run(&mut program, SimdCapabilities::baseline()), Changed::No);
}

// ── a record read at a stride ─────────────────────────────────────────────

/// Elements in one record of the interleaved buffer the fixtures read.
const RECORD_WIDTH: i128 = 3;

/// Elements of each buffer a fixture declares: more records than the loop reads.
const RECORD_BUFFER_ELEMENTS: i128 = RECORD_WIDTH * LONG_ENOUGH * 2;

/// The second and third plane a record is split into.
const SECOND_PLANE: u32 = 13;
const THIRD_PLANE: u32 = 14;

/// `buffer[stride * i + member]`.
fn record_member(buffer: u32, stride: i128, member: i128) -> HirExpr {
    let scaled = arith(
        ArithOp::Mul,
        int(stride),
        local(INDUCTION, HirType::I32),
        HirType::I32,
    );
    let index = arith(ArithOp::Add, scaled, int(member), HirType::I32);
    let mut read = load(buffer, HirType::I32);
    let HirExprKind::Index(access) = &mut read.kind else {
        panic!("the fixture builds an index read");
    };
    *access.idx = index;
    read
}

/// `let local = new i32[RECORD_BUFFER_ELEMENTS];` — a buffer of its own, which
/// the alias map traces to an allocation no other local shares.
fn fresh_buffer(id: u32) -> HirStmt {
    let ty = HirType::HeapOwned(Box::new(HirType::I32));
    let allocation = node(
        ty.clone(),
        HirExprKind::NewArray(HirNewArray {
            elem: HirType::I32,
            count: Box::new(int(RECORD_BUFFER_ELEMENTS)),
            strategy: HirAllocStrategy::LibcUnzeroed,
            count_proof: Box::new(ArrayCountProof {
                check: ArrayCountCheck::None,
                ..Default::default()
            }),
            data_init: DataInit::Unzeroed,
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    statement(HirStmtKind::VariableDecl(HirVariableDecl {
        local: LocalId::new(id),
        name: "buffer".into(),
        ty,
        init: Some(allocation),
        mutability: Mutability::Mutable,
    }))
}

/// Whether the buffers of a deinterleaving loop are declared in the function,
/// so that no two of them can be the same allocation.
#[derive(Clone, Copy)]
enum BufferApartness {
    ProvenApart,
    MayOverlap,
}

/// `plane_k[i] = image[3 * i + member_k]` for each member: the planes come out
/// of one interleaved buffer.
fn deinterleaving_loop(members: &[i128], apartness: BufferApartness) -> Vec<HirStmt> {
    let planes = [DESTINATION, SECOND_PLANE, THIRD_PLANE];
    let mut statements = Vec::new();
    match apartness {
        BufferApartness::ProvenApart => {
            statements.push(fresh_buffer(SOURCE));
            statements.extend(planes.iter().map(|plane| fresh_buffer(*plane)));
        }
        BufferApartness::MayOverlap => {}
    }
    let stores = members
        .iter()
        .zip(planes)
        .map(|(member, plane)| {
            let read = record_member(SOURCE, RECORD_WIDTH, *member);
            store(plane, HirType::I32, read)
        })
        .collect();
    statements.push(counted(local(BOUND, HirType::I32), stores));
    statements
}

/// The members the pass reads a record of three through.
fn record_members_read(outcome: &Rewritten) -> BTreeSet<u32> {
    shapes(outcome)
        .calls
        .iter()
        .filter_map(|op| match op {
            VectorOp::LoadInterleaved { stride, member } if *stride == 3 => {
                Some(u32::from(*member))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn test_run_reads_a_whole_record_one_wide_load_per_member() {
    let outcome = rewrite(
        deinterleaving_loop(&[0, 1, 2], BufferApartness::ProvenApart),
        FpMode::default(),
    );
    assert!(vectorised(&outcome));
    assert_eq!(record_members_read(&outcome), BTreeSet::from([0, 1, 2]));
    assert!(
        !shapes(&outcome).calls.contains(&VectorOp::Load),
        "every read of the image is a record read"
    );
}

/// The image and the planes are parameters of a callee as far as the alias map
/// can tell: nothing separates them, and a wide read before the stores of its
/// chunk could miss what an earlier lane stored.
#[test]
fn test_run_leaves_a_record_read_scalar_when_the_buffers_may_overlap() {
    let outcome = rewrite(
        deinterleaving_loop(&[0, 1, 2], BufferApartness::MayOverlap),
        FpMode::default(),
    );
    assert!(!vectorised(&outcome));
    let (blocker, detail) = declined(&outcome);
    assert_eq!(blocker, Blocker::LoopShapeNotVectorisable);
    assert!(detail.contains("proves the two apart"), "{detail}");
}

#[test]
fn test_run_leaves_a_record_read_scalar_when_a_member_is_never_read() {
    let outcome = rewrite(
        deinterleaving_loop(&[0, 2], BufferApartness::ProvenApart),
        FpMode::default(),
    );
    assert!(!vectorised(&outcome));
    let (_, detail) = declined(&outcome);
    assert!(detail.contains("some elements of a record"), "{detail}");
}

// ── a match as a chain of selects ─────────────────────────────────────────

/// The three values a `match` fixture chooses between.
const ARM_FIRST: u32 = 21;
const ARM_SECOND: u32 = 22;
const ARM_FALLBACK: u32 = 23;

fn match_arm(pattern: HirPattern, body: HirExpr) -> HirMatchArm {
    HirMatchArm {
        pattern,
        guard: None,
        body,
        span: span(),
    }
}

/// `match key[i] { 0 => first, 1 => second, _ => fallback }`.
fn three_way() -> Vec<HirMatchArm> {
    vec![
        match_arm(HirPattern::IntLiteral(0), local(ARM_FIRST, HirType::I32)),
        match_arm(HirPattern::IntLiteral(1), local(ARM_SECOND, HirType::I32)),
        match_arm(HirPattern::Wildcard, local(ARM_FALLBACK, HirType::I32)),
    ]
}

/// `for (i of 0..n) { d[i] = match key[i] { arms } }`.
fn match_store(arms: Vec<HirMatchArm>) -> Vec<HirStmt> {
    let chosen = node(
        HirType::I32,
        HirExprKind::Match(HirMatch {
            scrutinee: Box::new(load(SOURCE, HirType::I32)),
            arms,
        }),
    );
    vec![counted(
        local(BOUND, HirType::I32),
        vec![store(DESTINATION, HirType::I32, chosen)],
    )]
}

/// The scalar a splat is the broadcast of, for the first `select` the pass built.
#[derive(Default)]
struct OutermostSelect {
    taken: Option<LocalId>,
}

impl HirVisit for OutermostSelect {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let (None, HirExprKind::Call(call)) = (self.taken, &expr.kind) {
            if let HirCallTarget::VectorBuiltin {
                op: VectorOp::Select,
                ..
            } = call.target
            {
                self.taken = call.args.get(1).and_then(|taken| match &taken.kind {
                    HirExprKind::Call(splat) => splat.args.first().and_then(HirExpr::reads_local),
                    _ => None,
                });
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[test]
fn test_run_turns_a_match_over_an_integer_into_nested_lane_selects() {
    let outcome = rewrite(match_store(three_way()), FpMode::default());
    assert!(vectorised(&outcome));
    let calls = shapes(&outcome).calls;
    let count = |wanted: VectorOp| calls.iter().filter(|op| **op == wanted).count();
    assert_eq!(count(VectorOp::Select), 2, "one select per tested arm");
    assert_eq!(count(VectorOp::Eq), 2, "one comparison per tested arm");
}

/// `match k { 0 => a, 0 => b, _ => c }`: the arm written first answers, as in
/// the scalar `match`, so the outermost select takes `a`.
#[test]
fn test_run_keeps_the_first_of_two_overlapping_arms_outermost() {
    let arms = vec![
        match_arm(HirPattern::IntLiteral(0), local(ARM_FIRST, HirType::I32)),
        match_arm(HirPattern::IntLiteral(0), local(ARM_SECOND, HirType::I32)),
        match_arm(HirPattern::Wildcard, local(ARM_FALLBACK, HirType::I32)),
    ];
    let outcome = rewrite(match_store(arms), FpMode::default());
    assert!(vectorised(&outcome));
    let mut found = OutermostSelect::default();
    found.visit_block(&outcome.program.functions[0].body);
    assert_eq!(found.taken, Some(LocalId::new(ARM_FIRST)));
}

#[test]
fn test_run_leaves_a_match_with_a_guard_scalar() {
    let mut arms = three_way();
    arms[0].guard = Some(compare(
        CmpOp::Greater,
        local(ARM_SECOND, HirType::I32),
        int(0),
        HirType::I32,
    ));
    let outcome = rewrite(match_store(arms), FpMode::default());
    assert!(!vectorised(&outcome));
    let (_, detail) = declined(&outcome);
    assert!(detail.contains("no lane form"), "{detail}");
}

#[test]
fn test_run_leaves_a_match_with_no_catch_all_scalar() {
    let mut arms = three_way();
    arms.pop();
    assert!(!vectorised(&rewrite(match_store(arms), FpMode::default())));
}

/// `for (i of 0..n) { d[i] = match a[i] > b[i] { arms } }`.
fn match_on_comparison(arms: Vec<HirMatchArm>) -> Vec<HirStmt> {
    let wins = compare(
        CmpOp::Greater,
        load(SOURCE, HirType::I32),
        load(OTHER_SOURCE, HirType::I32),
        HirType::I32,
    );
    let chosen = node(
        HirType::I32,
        HirExprKind::Match(HirMatch {
            scrutinee: Box::new(wins),
            arms,
        }),
    );
    vec![counted(
        local(BOUND, HirType::I32),
        vec![store(DESTINATION, HirType::I32, chosen)],
    )]
}

/// `match a[i] > b[i] { true => a[i], false => b[i] }` is the ternary the
/// comparison would have been: one select over one mask, whichever order the
/// flags are written in and whether the second arm names its flag or closes.
#[test]
fn test_run_turns_a_match_over_a_comparison_into_one_lane_select() {
    let higher = || load(SOURCE, HirType::I32);
    let lower = || load(OTHER_SOURCE, HirType::I32);
    let spellings = [
        vec![
            match_arm(HirPattern::BoolLiteral(true), higher()),
            match_arm(HirPattern::BoolLiteral(false), lower()),
        ],
        vec![
            match_arm(HirPattern::BoolLiteral(false), lower()),
            match_arm(HirPattern::BoolLiteral(true), higher()),
        ],
        vec![
            match_arm(HirPattern::BoolLiteral(true), higher()),
            match_arm(HirPattern::Wildcard, lower()),
        ],
    ];
    for arms in spellings {
        let outcome = rewrite(match_on_comparison(arms), FpMode::default());
        assert!(vectorised(&outcome));
        let calls = shapes(&outcome).calls;
        assert_eq!(
            calls.iter().filter(|op| **op == VectorOp::Select).count(),
            1
        );
        assert!(calls.contains(&VectorOp::Gt));
    }
}

#[test]
fn test_run_leaves_a_match_over_a_comparison_with_one_flag_scalar() {
    let arms = vec![match_arm(
        HirPattern::BoolLiteral(true),
        load(SOURCE, HirType::I32),
    )];
    assert!(!vectorised(&rewrite(
        match_on_comparison(arms),
        FpMode::default()
    )));
}

#[test]
fn test_run_leaves_a_match_that_binds_the_key_scalar() {
    let mut arms = three_way();
    arms[2].pattern = HirPattern::Binding(LocalId::new(ARM_FALLBACK));
    assert!(!vectorised(&rewrite(match_store(arms), FpMode::default())));
}

// ── the claim about a lane index ──────────────────────────────────────────

/// What each addition forming the index of a vector `load` carries.
#[derive(Default)]
struct LaneIndexAdds {
    exactness: Vec<OverflowSafety>,
}

impl HirVisit for LaneIndexAdds {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            if let HirCallTarget::VectorBuiltin {
                op: VectorOp::Load, ..
            } = call.target
            {
                if let Some(HirExprKind::ArithBinary(add)) = call.args.get(1).map(|i| &i.kind) {
                    self.exactness.push(add.exactness);
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

fn index_additions(outcome: &Rewritten) -> Vec<OverflowSafety> {
    let mut found = LaneIndexAdds::default();
    found.visit_block(&outcome.program.functions[0].body);
    found.exactness
}

/// `total = total + a[i]` where the scalar read was guarded, so the vector loop
/// restates the guard and states what it proves about the indices.
fn guarded_sum() -> Vec<HirStmt> {
    let mut read = load(SOURCE, HirType::I32);
    let HirExprKind::Index(access) = &mut read.kind else {
        panic!("the fixture builds an index read");
    };
    access.len_source = HirLenSource::Header;
    vec![counted(
        local(BOUND, HirType::I32),
        vec![fold(ArithOp::Add, HirType::I32, read)],
    )]
}

#[test]
fn test_run_marks_the_index_additions_of_a_covered_read_exact() {
    let outcome = rewrite(guarded_sum(), FpMode::default());
    assert!(vectorised(&outcome));
    let additions = index_additions(&outcome);
    assert!(
        !additions.is_empty(),
        "the interleaved chains add an offset"
    );
    assert!(
        additions
            .iter()
            .all(|claim| claim.fit.value == ArithFit::ProvenBothWays),
        "{additions:?}"
    );
}

/// A read through a raw buffer carries no guard to restate, so no claim.
#[test]
fn test_run_leaves_the_index_additions_of_an_unguarded_read_wrapping() {
    let body = vec![counted(
        local(BOUND, HirType::I32),
        vec![fold(ArithOp::Add, HirType::I32, load(SOURCE, HirType::I32))],
    )];
    let outcome = rewrite(body, FpMode::default());
    assert!(vectorised(&outcome));
    let additions = index_additions(&outcome);
    assert!(
        !additions.is_empty(),
        "the interleaved chains add an offset"
    );
    assert!(
        additions
            .iter()
            .all(|claim| claim.meaning == ArithOverflow::Wrapping),
        "{additions:?}"
    );
}

// ── a `bool` read as a test ───────────────────────────────────────────────

const FLAG_PARAMETER: u32 = 3;
const NAMED_FLAG: u32 = 31;

fn flag_parameter() -> HirExpr {
    node(
        HirType::Bool,
        HirExprKind::Param(ParamId::new(FLAG_PARAMETER)),
    )
}

fn not(operand: HirExpr) -> HirExpr {
    node(
        HirType::Bool,
        HirExprKind::Unary(HirUnaryExpr {
            op: UnaryOp::LogicalNot,
            operand: Box::new(operand),
            exactness: Default::default(),
        }),
    )
}

/// `d[i] = test ? a[i] : b[i]`.
fn selected_by_test(test: HirExpr) -> Vec<HirStmt> {
    let chosen = ternary(
        test,
        load(SOURCE, HirType::I32),
        load(OTHER_SOURCE, HirType::I32),
        HirType::I32,
    );
    vec![counted(
        local(BOUND, HirType::I32),
        vec![store(DESTINATION, HirType::I32, chosen)],
    )]
}

/// A value the loop never writes is one answer for every lane, so it is no test
/// of them: the journal names the flag, not an unknown expression.
#[test]
fn test_run_names_a_bool_parameter_read_as_a_test_a_flag() {
    let outcome = rewrite(selected_by_test(flag_parameter()), FpMode::default());
    assert!(!vectorised(&outcome));
    assert_eq!(declined(&outcome).0, Blocker::FlagNotATest);
}

#[test]
fn test_run_names_a_negated_bool_parameter_a_flag() {
    let outcome = rewrite(selected_by_test(not(flag_parameter())), FpMode::default());
    assert!(!vectorised(&outcome));
    assert_eq!(declined(&outcome).0, Blocker::FlagNotATest);
}

/// `let m = !flag; d[i] = m ? a[i] : b[i]`: the refusal is the one the negated
/// operand names, not the statement's.
#[test]
fn test_run_names_a_bool_bound_to_a_negated_parameter_a_flag() {
    let declaration = statement(HirStmtKind::VariableDecl(HirVariableDecl {
        local: LocalId::new(NAMED_FLAG),
        name: "m".into(),
        ty: HirType::Bool,
        init: Some(not(flag_parameter())),
        mutability: Mutability::Immutable,
    }));
    let chosen = ternary(
        local(NAMED_FLAG, HirType::Bool),
        load(SOURCE, HirType::I32),
        load(OTHER_SOURCE, HirType::I32),
        HirType::I32,
    );
    let body = vec![counted(
        local(BOUND, HirType::I32),
        vec![declaration, store(DESTINATION, HirType::I32, chosen)],
    )];
    let outcome = rewrite(body, FpMode::default());
    assert!(!vectorised(&outcome));
    assert_eq!(declined(&outcome).0, Blocker::FlagNotATest);
}

/// The control: the same select over a comparison vectorises.
#[test]
fn test_run_vectorises_a_select_over_a_comparison_beside_the_flag_cases() {
    let wins = compare(
        CmpOp::Greater,
        load(SOURCE, HirType::I32),
        load(OTHER_SOURCE, HirType::I32),
        HirType::I32,
    );
    assert!(vectorised(&rewrite(
        selected_by_test(not(wins)),
        FpMode::default()
    )));
}
