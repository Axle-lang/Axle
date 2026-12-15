//! Unit tests of the vectorisation engine over hand-built descriptions: every
//! plan it can return and every reason it refuses.

use crate::induction::{Poly, Recurrence};

use super::*;

const I32: Lane = Lane {
    bits: 32,
    class: LaneClass::Signed,
};
const I8: Lane = Lane {
    bits: 8,
    class: LaneClass::Signed,
};
const U32: Lane = Lane {
    bits: 32,
    class: LaneClass::Unsigned,
};
const F32: Lane = Lane {
    bits: 32,
    class: LaneClass::Float,
};
const F64: Lane = Lane {
    bits: 64,
    class: LaneClass::Float,
};
const U8: Lane = Lane {
    bits: 8,
    class: LaneClass::Unsigned,
};
const U16: Lane = Lane {
    bits: 16,
    class: LaneClass::Unsigned,
};
const I64: Lane = Lane {
    bits: 64,
    class: LaneClass::Signed,
};
const SOURCE: u32 = 0;
const OTHER_SOURCE: u32 = 1;
const DESTINATION: u32 = 2;
const BASELINE_BITS: u32 = 128;
const AVX512_BITS: u32 = 512;
const MIN_TRIP: u64 = 8;
const MOST_ACCUMULATORS: u32 = 4;

fn target(widest_register_bits: u32) -> Target {
    Target {
        widest_register_bits,
        narrowest_register_bits: BASELINE_BITS,
        min_trip_count: MIN_TRIP,
        max_accumulators: MOST_ACCUMULATORS,
        contraction: Contraction::Keep,
        reassociation: Reassociation::Forbidden,
    }
}

fn access(buffer: u32, offset: i128, guard: GuardOwed) -> Access {
    strided_access(buffer, 1, offset, guard)
}

/// `buffer[stride * i + offset]`.
fn strided_access(buffer: u32, stride: i128, offset: i128, guard: GuardOwed) -> Access {
    let origin = Poly::constant(offset).expect("a small literal");
    Access {
        buffer: BufferId(buffer),
        index: Recurrence::counter(origin, INDUCTION_LEVEL, stride),
        guard,
    }
}

/// A loop under construction: nodes are appended and named by their position.
struct Body {
    nodes: Vec<Node>,
    stmts: Vec<Stmt>,
    distinct: Vec<DistinctPair>,
    residual: Residual,
}

impl Body {
    fn new() -> Self {
        Body {
            nodes: Vec::new(),
            stmts: Vec::new(),
            distinct: Vec::new(),
            residual: Residual::ScalarOnly,
        }
    }

    fn node(&mut self, expr: Expr, lane: Lane) -> ExprId {
        self.nodes.push(Node { expr, lane });
        ExprId(u32::try_from(self.nodes.len() - 1).expect("a small arena"))
    }

    fn load(&mut self, buffer: u32, offset: i128, lane: Lane) -> ExprId {
        self.node(Expr::Load(access(buffer, offset, GuardOwed::Nothing)), lane)
    }

    fn guarded_load(&mut self, buffer: u32, offset: i128, lane: Lane) -> ExprId {
        self.node(
            Expr::Load(access(buffer, offset, GuardOwed::Precheck)),
            lane,
        )
    }

    /// The load of member `member` of the `stride`-wide records of `buffer`.
    fn member_load(&mut self, buffer: u32, stride: i128, member: i128, lane: Lane) -> ExprId {
        let access = strided_access(buffer, stride, member, GuardOwed::Nothing);
        self.node(Expr::Load(access), lane)
    }

    fn binary(&mut self, op: BinaryOp, lhs: ExprId, rhs: ExprId, lane: Lane) -> ExprId {
        let expr = Expr::Binary {
            op,
            lhs,
            rhs,
            trap: TrapRisk::Cannot,
        };
        self.node(expr, lane)
    }

    fn compare(&mut self, op: CompareOp, lhs: ExprId, rhs: ExprId, lane: Lane) -> ExprId {
        self.node(Expr::Compare { op, lhs, rhs }, lane)
    }

    fn select(
        &mut self,
        condition: ExprId,
        taken: ExprId,
        otherwise: ExprId,
        lane: Lane,
    ) -> ExprId {
        let expr = Expr::Select {
            condition,
            taken,
            otherwise,
        };
        self.node(expr, lane)
    }

    fn mask_join(&mut self, op: MaskOp, lhs: ExprId, rhs: ExprId, lane: Lane) -> ExprId {
        self.node(Expr::MaskBinary { op, lhs, rhs }, lane)
    }

    fn mask_not(&mut self, operand: ExprId, lane: Lane) -> ExprId {
        self.node(Expr::MaskNot { operand }, lane)
    }

    /// `let temp = value;` and a read of it in `lane`.
    fn bind(&mut self, temp: u32, value: ExprId, lane: Lane) -> ExprId {
        self.stmts.push(Stmt::Let {
            temp: TempId(temp),
            value,
        });
        self.node(Expr::Temp(TempId(temp)), lane)
    }

    fn store(&mut self, buffer: u32, value: ExprId) {
        let access = access(buffer, 0, GuardOwed::Nothing);
        self.stmts.push(Stmt::Store { access, value });
    }

    fn reduce(&mut self, accumulator: u32, op: ReduceOp, operand: ExprId) {
        self.stmts.push(Stmt::Reduce {
            accumulator: AccumulatorId(accumulator),
            op,
            operand,
        });
    }

    fn finish(self, trip: Trip) -> Loop {
        Loop {
            trip,
            start: Start::Literal(0),
            counter: Counter::Signed { bits: 32 },
            bounds: Bounds::Stable,
            residual: self.residual,
            nodes: self.nodes,
            stmts: self.stmts,
            distinct: self.distinct,
        }
    }
}

/// `d[i] = a[i] * b[i]` over `trip`.
fn zip_map(trip: Trip) -> Loop {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let b = body.load(OTHER_SOURCE, 0, I32);
    let product = body.binary(BinaryOp::Mul, a, b, I32);
    body.store(DESTINATION, product);
    body.finish(trip)
}

/// `acc = acc + a[i]` over `trip`, in `lane`.
fn sum(trip: Trip, lane: Lane) -> Loop {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, lane);
    body.reduce(0, ReduceOp::Add, a);
    body.finish(trip)
}

fn plan_of(described: &Loop, on: &Target) -> Plan {
    match plan(described, on) {
        Verdict::Vectorise(plan) => plan,
        Verdict::Refuse(refusal) => panic!("expected a plan, refused with {refusal:?}"),
    }
}

fn refusal_of(described: &Loop, on: &Target) -> Refusal {
    match plan(described, on) {
        Verdict::Refuse(refusal) => refusal,
        Verdict::Vectorise(plan) => panic!("expected a refusal, planned {plan:?}"),
    }
}

// ── lane selection and the remainder ──────────────────────────────────────

#[test]
fn test_plan_zip_map_runtime_fills_the_register_and_keeps_a_scalar_tail() {
    let plan = plan_of(&zip_map(Trip::Runtime), &target(BASELINE_BITS));
    assert_eq!(plan.lanes, 4);
    assert_eq!(plan.tail, Tail::Scalar);
    assert_eq!(plan.accumulators, 1);
}

#[test]
fn test_plan_takes_the_widest_register_the_trip_fills() {
    let wide = target(AVX512_BITS);
    assert_eq!(plan_of(&zip_map(Trip::Constant(64)), &wide).lanes, 16);
    assert_eq!(plan_of(&zip_map(Trip::Runtime), &wide).lanes, 16);
}

/// Twelve iterations fill eight 32-bit lanes but not sixteen: a wide host must
/// narrow, or it would vectorise less than a narrow one.
#[test]
fn test_plan_narrows_to_the_width_a_constant_trip_fills() {
    let wide = target(AVX512_BITS);
    assert_eq!(plan_of(&zip_map(Trip::Constant(12)), &wide).lanes, 8);
}

#[test]
fn test_plan_refuses_a_constant_trip_below_the_floor() {
    let refusal = refusal_of(&zip_map(Trip::Constant(5)), &target(AVX512_BITS));
    assert_eq!(refusal, Refusal::TripCountBelowVectorFloor);
}

/// The engine answers the floor question exactly as [`TripEvidence`] does,
/// at the edge and on both sides of it.
#[test]
fn test_plan_floor_edge_agrees_with_the_shared_floor_question() {
    for count in [MIN_TRIP - 1, MIN_TRIP, MIN_TRIP + 1] {
        let verdict = plan(&zip_map(Trip::Constant(count)), &target(BASELINE_BITS));
        let refused = matches!(verdict, Verdict::Refuse(Refusal::TripCountBelowVectorFloor));
        assert_eq!(
            refused,
            TripEvidence::Exact(count).is_below_floor(MIN_TRIP),
            "count {count}"
        );
    }
}

#[test]
fn test_plan_refuses_a_reversed_range() {
    let refusal = refusal_of(&zip_map(Trip::Constant(0)), &target(BASELINE_BITS));
    assert_eq!(refusal, Refusal::TripCountBelowVectorFloor);
}

#[test]
fn test_plan_constant_multiple_of_the_lanes_has_no_tail() {
    let plan = plan_of(&zip_map(Trip::Constant(64)), &target(BASELINE_BITS));
    assert_eq!(plan.tail, Tail::Empty);
}

#[test]
fn test_plan_the_widest_lane_in_the_loop_sizes_the_vector() {
    let mut body = Body::new();
    let narrow = body.load(SOURCE, 0, I8);
    let widened = body.node(Expr::Convert { operand: narrow }, I32);
    body.store(DESTINATION, widened);
    let plan = plan_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
    assert_eq!(plan.lanes, 4);
}

#[test]
fn test_plan_refuses_a_lane_with_no_vector_form() {
    let mut body = Body::new();
    let odd = Lane {
        bits: 24,
        class: LaneClass::Signed,
    };
    let a = body.load(SOURCE, 0, odd);
    body.store(DESTINATION, a);
    let refusal = refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
    assert_eq!(refusal, Refusal::LaneNotVectorisable);
}

// ── the overlapping final vector ──────────────────────────────────────────

fn distinct_map(trip: Trip) -> Loop {
    let mut described = zip_map(trip);
    described.residual = Residual::MayOverlap;
    for source in [SOURCE, OTHER_SOURCE] {
        described.distinct.push(DistinctPair {
            first: BufferId(source),
            second: BufferId(DESTINATION),
        });
    }
    described
}

#[test]
fn test_plan_overlaps_the_final_vector_when_destination_is_distinct() {
    let plan = plan_of(&distinct_map(Trip::Constant(37)), &target(BASELINE_BITS));
    assert_eq!(plan.tail, Tail::Overlap(OverlapEntry::Always));
}

#[test]
fn test_plan_overlap_of_a_runtime_trip_waits_for_a_full_vector() {
    let plan = plan_of(&distinct_map(Trip::Runtime), &target(BASELINE_BITS));
    assert_eq!(plan.tail, Tail::Overlap(OverlapEntry::WhenRoom));
}

#[test]
fn test_plan_keeps_the_scalar_tail_when_a_source_may_alias_the_destination() {
    let mut described = distinct_map(Trip::Constant(37));
    described.distinct.pop();
    let plan = plan_of(&described, &target(BASELINE_BITS));
    assert_eq!(plan.tail, Tail::Scalar);
}

#[test]
fn test_plan_keeps_the_scalar_tail_when_the_destination_is_read_back() {
    let mut body = Body::new();
    body.residual = Residual::MayOverlap;
    let old = body.load(DESTINATION, 0, I32);
    let one = body.node(Expr::Invariant, I32);
    let bumped = body.binary(BinaryOp::Add, old, one, I32);
    body.store(DESTINATION, bumped);
    let plan = plan_of(&body.finish(Trip::Constant(37)), &target(BASELINE_BITS));
    assert_eq!(plan.tail, Tail::Scalar);
}

#[test]
fn test_plan_keeps_the_scalar_tail_when_the_caller_cannot_overlap() {
    let mut described = distinct_map(Trip::Constant(37));
    described.residual = Residual::ScalarOnly;
    let plan = plan_of(&described, &target(BASELINE_BITS));
    assert_eq!(plan.tail, Tail::Scalar);
}

#[test]
fn test_plan_never_overlaps_a_reduction() {
    let mut described = sum(Trip::Constant(37), I32);
    described.residual = Residual::MayOverlap;
    let plan = plan_of(&described, &target(BASELINE_BITS));
    assert_eq!(plan.tail, Tail::Scalar);
}

// ── reductions and the accumulator count ──────────────────────────────────

#[test]
fn test_plan_integer_sum_interleaves_accumulators_and_needs_a_cleanup() {
    let plan = plan_of(&sum(Trip::Runtime, I32), &target(BASELINE_BITS));
    assert_eq!(plan.accumulators, MOST_ACCUMULATORS);
    assert_eq!(plan.cleanup, Cleanup::Needed);
    assert_eq!(plan.chunk(), 16);
}

#[test]
fn test_plan_integer_sum_over_whole_chunks_needs_no_cleanup() {
    let plan = plan_of(&sum(Trip::Constant(64), I32), &target(BASELINE_BITS));
    assert_eq!(plan.accumulators, MOST_ACCUMULATORS);
    assert_eq!(plan.cleanup, Cleanup::Unneeded);
}

#[test]
fn test_plan_fewer_accumulators_when_the_trip_cannot_fill_them() {
    let plan = plan_of(&sum(Trip::Constant(8), I32), &target(BASELINE_BITS));
    assert_eq!(plan.accumulators, 2);
}

#[test]
fn test_plan_float_sum_is_refused_unless_reassociation_is_allowed() {
    let described = sum(Trip::Runtime, F32);
    let forbidden = target(BASELINE_BITS);
    assert_eq!(
        refusal_of(&described, &forbidden),
        Refusal::FloatReassociation
    );
    let allowed = Target {
        reassociation: Reassociation::Allowed,
        ..forbidden
    };
    assert_eq!(plan_of(&described, &allowed).lanes, 4);
}

#[test]
fn test_plan_every_integer_reduction_operator_is_exact() {
    for op in [
        ReduceOp::Add,
        ReduceOp::Mul,
        ReduceOp::And,
        ReduceOp::Or,
        ReduceOp::Xor,
        ReduceOp::Min,
        ReduceOp::Max,
    ] {
        let mut body = Body::new();
        let a = body.load(SOURCE, 0, U32);
        body.reduce(0, op, a);
        let verdict = plan(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
        assert!(matches!(verdict, Verdict::Vectorise(_)), "{op:?}");
    }
}

#[test]
fn test_plan_refuses_a_bitwise_reduction_over_floats() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, F32);
    body.reduce(0, ReduceOp::Xor, a);
    let on = Target {
        reassociation: Reassociation::Allowed,
        ..target(BASELINE_BITS)
    };
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &on),
        Refusal::BitwiseReductionOnFloat
    );
}

#[test]
fn test_plan_refuses_two_reductions_into_one_accumulator() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    body.reduce(0, ReduceOp::Add, a);
    body.reduce(0, ReduceOp::Add, a);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::AccumulatorReducedTwice
    );
}

#[test]
fn test_plan_two_accumulators_in_one_loop_are_independent_reductions() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let b = body.load(OTHER_SOURCE, 0, I32);
    body.reduce(0, ReduceOp::Add, a);
    body.reduce(1, ReduceOp::Max, b);
    let verdict = plan(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
    assert!(matches!(verdict, Verdict::Vectorise(_)));
}

#[test]
fn test_plan_refuses_a_read_of_the_accumulator() {
    let mut body = Body::new();
    let acc = body.node(Expr::Accumulator(AccumulatorId(0)), I32);
    body.reduce(0, ReduceOp::Add, acc);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::AccumulatorRead
    );
}

// ── lane-wise legality ────────────────────────────────────────────────────

#[test]
fn test_plan_refuses_the_induction_used_as_data() {
    let mut body = Body::new();
    let i = body.node(Expr::Induction, I32);
    body.store(DESTINATION, i);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::InductionUsedAsValue
    );
}

#[test]
fn test_plan_refuses_a_division_or_remainder_that_may_trap() {
    for op in [BinaryOp::Div, BinaryOp::Rem] {
        let mut body = Body::new();
        let a = body.load(SOURCE, 0, I32);
        let b = body.load(OTHER_SOURCE, 0, I32);
        let result = body.node(
            Expr::Binary {
                op,
                lhs: a,
                rhs: b,
                trap: TrapRisk::May,
            },
            I32,
        );
        body.store(DESTINATION, result);
        assert_eq!(
            refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
            Refusal::MayTrap,
            "{op:?}"
        );
    }
}

#[test]
fn test_plan_admits_a_remainder_by_a_safe_literal_on_every_integer_lane() {
    for lane in [I8, I32, U32] {
        let mut body = Body::new();
        let a = body.load(SOURCE, 0, lane);
        let divisor = body.node(Expr::Invariant, lane);
        let remainder = body.binary(BinaryOp::Rem, a, divisor, lane);
        body.store(DESTINATION, remainder);
        plan_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
    }
}

#[test]
fn test_plan_refuses_a_remainder_over_float_lanes() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, F32);
    let divisor = body.node(Expr::Invariant, F32);
    let remainder = body.binary(BinaryOp::Rem, a, divisor, F32);
    body.store(DESTINATION, remainder);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::RemainderOnFloat
    );
}

#[test]
fn test_plan_admits_float_negation() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, F32);
    let negated = body.node(
        Expr::Unary {
            op: UnaryOp::Negate,
            operand: a,
        },
        F32,
    );
    body.store(DESTINATION, negated);
    plan_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
}

#[test]
fn test_plan_refuses_bitwise_float_operations() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, F32);
    let b = body.load(OTHER_SOURCE, 0, F32);
    let masked = body.binary(BinaryOp::And, a, b, F32);
    body.store(DESTINATION, masked);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::BitwiseOnFloat
    );

    let mut body = Body::new();
    let a = body.load(SOURCE, 0, F32);
    let complemented = body.node(
        Expr::Unary {
            op: UnaryOp::Complement,
            operand: a,
        },
        F32,
    );
    body.store(DESTINATION, complemented);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::BitwiseOnFloat
    );
}

#[test]
fn test_plan_admits_a_shift_by_a_count_every_lane_shares() {
    for op in [
        BinaryOp::ShiftLeft,
        BinaryOp::ShiftRight,
        BinaryOp::ShiftRightLogical,
    ] {
        let mut body = Body::new();
        let a = body.load(SOURCE, 0, I32);
        let count = body.node(Expr::Invariant, I32);
        let shifted = body.binary(op, a, count, I32);
        body.store(DESTINATION, shifted);
        plan_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
    }
}

#[test]
fn test_plan_admits_a_count_computed_from_invariants() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let base = body.node(Expr::Invariant, I32);
    let mask = body.node(Expr::Invariant, I32);
    let count = body.binary(BinaryOp::And, base, mask, I32);
    let shifted = body.binary(BinaryOp::ShiftRight, a, count, I32);
    body.store(DESTINATION, shifted);
    plan_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
}

#[test]
fn test_plan_refuses_a_shift_whose_count_differs_per_lane() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let counts = body.load(OTHER_SOURCE, 0, I32);
    let shifted = body.binary(BinaryOp::ShiftLeft, a, counts, I32);
    body.store(DESTINATION, shifted);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::ShiftCountVaries
    );
}

#[test]
fn test_plan_refuses_a_count_derived_from_a_load_through_an_operator() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let counts = body.load(OTHER_SOURCE, 0, I32);
    let negated = body.node(
        Expr::Unary {
            op: UnaryOp::Negate,
            operand: counts,
        },
        I32,
    );
    let mask = body.node(Expr::Invariant, I32);
    let count = body.binary(BinaryOp::And, negated, mask, I32);
    let shifted = body.binary(BinaryOp::ShiftRight, a, count, I32);
    body.store(DESTINATION, shifted);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::ShiftCountVaries
    );
}

#[test]
fn test_plan_refuses_a_count_that_is_a_select_of_invariants() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let left = body.node(Expr::Invariant, I32);
    let right = body.node(Expr::Invariant, I32);
    let condition = body.compare(CompareOp::Lt, left, right, I32);
    let count = body.select(condition, left, right, I32);
    let shifted = body.binary(BinaryOp::ShiftLeft, a, count, I32);
    body.store(DESTINATION, shifted);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::ShiftCountVaries
    );
}

#[test]
fn test_plan_admits_a_count_converted_from_an_invariant() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let narrow = body.node(Expr::Invariant, I8);
    let count = body.node(Expr::Convert { operand: narrow }, I32);
    let shifted = body.binary(BinaryOp::ShiftRightLogical, a, count, I32);
    body.store(DESTINATION, shifted);
    plan_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
}

#[test]
fn test_plan_admits_a_shift_chain_over_one_load() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let one = body.node(Expr::Invariant, I32);
    let right = body.binary(BinaryOp::ShiftRight, a, one, I32);
    let left = body.binary(BinaryOp::ShiftLeft, a, one, I32);
    let combined = body.binary(BinaryOp::Xor, right, left, I32);
    body.store(DESTINATION, combined);
    plan_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
}

#[test]
fn test_plan_refuses_a_shift_over_float_lanes() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, F32);
    let count = body.node(Expr::Invariant, F32);
    let shifted = body.binary(BinaryOp::ShiftLeft, a, count, F32);
    body.store(DESTINATION, shifted);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::BitwiseOnFloat
    );
}

#[test]
fn test_plan_admits_a_conversion_with_a_packed_form() {
    for (from, to) in [
        (I32, F32),
        (I32, F64),
        (I8, F32),
        (U8, F32),
        (U16, F64),
        (F32, F64),
        (F64, F32),
    ] {
        let mut body = Body::new();
        let a = body.load(SOURCE, 0, from);
        let converted = body.node(Expr::Convert { operand: a }, to);
        body.store(DESTINATION, converted);
        plan_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
    }
}

/// A float into an integer saturates, and a 64-bit or unsigned 32-bit integer
/// into a float has no packed instruction: each would run scalar per lane.
#[test]
fn test_plan_refuses_a_conversion_without_a_packed_form() {
    for (from, to) in [
        (F32, I32),
        (F32, I8),
        (F64, I64),
        (F32, U8),
        (I64, F64),
        (I64, F32),
        (U32, F32),
        (U32, F64),
    ] {
        let mut body = Body::new();
        let a = body.load(SOURCE, 0, from);
        let converted = body.node(Expr::Convert { operand: a }, to);
        body.store(DESTINATION, converted);
        assert_eq!(
            refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
            Refusal::ConversionWithoutPackedForm,
            "{from:?} -> {to:?}"
        );
    }
}

#[test]
fn test_plan_keeps_every_integer_conversion() {
    for (from, to) in [(I8, I32), (I32, I8), (U8, U32), (I32, U32), (U32, I32)] {
        let mut body = Body::new();
        let a = body.load(SOURCE, 0, from);
        let converted = body.node(Expr::Convert { operand: a }, to);
        body.store(DESTINATION, converted);
        plan_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
    }
}

#[test]
fn test_plan_refuses_operands_in_different_lanes() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let b = body.load(OTHER_SOURCE, 0, U32);
    let mixed = body.binary(BinaryOp::Add, a, b, I32);
    body.store(DESTINATION, mixed);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MixedLanes
    );
}

#[test]
fn test_plan_refuses_what_the_caller_could_not_express() {
    let mut body = Body::new();
    let call = body.node(Expr::Opaque(Unsupported::Call), I32);
    body.store(DESTINATION, call);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::Unsupported(Unsupported::Call)
    );

    let mut body = Body::new();
    body.stmts.push(Stmt::Unsupported(Unsupported::Statement));
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::Unsupported(Unsupported::Statement)
    );
}

#[test]
fn test_plan_refuses_a_body_with_no_effect() {
    assert_eq!(
        refusal_of(&Body::new().finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::NoEffect
    );
}

#[test]
fn test_plan_refuses_a_node_that_reads_a_later_node() {
    let mut body = Body::new();
    let early = body.node(
        Expr::Unary {
            op: UnaryOp::Negate,
            operand: ExprId(5),
        },
        I32,
    );
    body.store(DESTINATION, early);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MalformedDescription
    );
}

// ── indices and the dependence rule ───────────────────────────────────────

fn offset_load_loop(source_offset: i128, distinct: bool) -> Loop {
    let mut body = Body::new();
    let shifted = body.load(SOURCE, source_offset, I32);
    body.store(DESTINATION, shifted);
    let mut described = body.finish(Trip::Runtime);
    if distinct {
        described.distinct.push(DistinctPair {
            first: BufferId(SOURCE),
            second: BufferId(DESTINATION),
        });
    }
    described
}

/// A load ahead of the induction is read before any lane overwrites it, in the
/// scalar order and in the vector one.
#[test]
fn test_plan_a_load_ahead_of_the_induction_is_sound_even_when_it_may_alias() {
    let verdict = plan(&offset_load_loop(1, false), &target(BASELINE_BITS));
    assert!(matches!(verdict, Verdict::Vectorise(_)));
}

/// `d[i] = s[i-1]` reads what the previous iteration may have stored.
#[test]
fn test_plan_a_load_behind_the_induction_refuses_when_it_may_alias() {
    assert_eq!(
        refusal_of(&offset_load_loop(-1, false), &target(BASELINE_BITS)),
        Refusal::LoopCarriedDependence
    );
}

#[test]
fn test_plan_a_load_behind_the_induction_is_sound_when_the_buffers_are_distinct() {
    let verdict = plan(&offset_load_loop(-1, true), &target(BASELINE_BITS));
    assert!(matches!(verdict, Verdict::Vectorise(_)));
}

#[test]
fn test_plan_a_shifted_load_after_a_store_to_the_same_buffer_refuses() {
    let mut body = Body::new();
    let first = body.load(SOURCE, 0, I32);
    body.store(DESTINATION, first);
    let again = body.load(DESTINATION, 1, I32);
    body.store(OTHER_SOURCE, again);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::LoopCarriedDependence
    );
}

#[test]
fn test_plan_a_same_index_load_after_a_store_to_the_same_buffer_is_sound() {
    let mut body = Body::new();
    let first = body.load(SOURCE, 0, I32);
    body.store(DESTINATION, first);
    let again = body.load(DESTINATION, 0, I32);
    body.store(OTHER_SOURCE, again);
    let verdict = plan(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
    assert!(matches!(verdict, Verdict::Vectorise(_)));
}

#[test]
fn test_plan_refuses_an_index_that_advances_further_than_a_record_may_span() {
    let mut body = Body::new();
    let wide = i128::from(MAX_INTERLEAVE_STRIDE) + 1;
    let strided = Access {
        buffer: BufferId(SOURCE),
        index: Recurrence::counter(Poly::zero(), INDUCTION_LEVEL, wide),
        guard: GuardOwed::Nothing,
    };
    let a = body.node(Expr::Load(strided), I32);
    body.store(DESTINATION, a);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::NonUnitStride
    );
}

#[test]
fn test_plan_refuses_an_index_that_walks_backwards() {
    let mut body = Body::new();
    let backwards = Access {
        buffer: BufferId(SOURCE),
        index: Recurrence::counter(Poly::zero(), INDUCTION_LEVEL, -1),
        guard: GuardOwed::Nothing,
    };
    let a = body.node(Expr::Load(backwards), I32);
    body.store(DESTINATION, a);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::NonUnitStride
    );
}

#[test]
fn test_plan_refuses_a_store_away_from_the_induction() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    body.stmts.push(Stmt::Store {
        access: access(DESTINATION, 1, GuardOwed::Nothing),
        value: a,
    });
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::StoreNotAtInduction
    );
}

// ── selects and masks ─────────────────────────────────────────────────────

/// `d[i] = a[i] > b[i] ? a[i] : b[i]`.
fn max_map() -> Body {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let b = body.load(OTHER_SOURCE, 0, I32);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    let chosen = body.select(wins, a, b, I32);
    body.store(DESTINATION, chosen);
    body
}

#[test]
fn test_plan_select_over_a_comparison_vectorises() {
    let verdict = plan(&max_map().finish(Trip::Runtime), &target(BASELINE_BITS));
    assert!(matches!(verdict, Verdict::Vectorise(_)));
}

#[test]
fn test_plan_refuses_a_select_whose_condition_is_not_a_comparison() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let b = body.load(OTHER_SOURCE, 0, I32);
    let chosen = body.select(a, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::SelectConditionNotAComparison
    );
}

#[test]
fn test_plan_refuses_a_comparison_used_as_a_value() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let b = body.load(OTHER_SOURCE, 0, I32);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    body.store(DESTINATION, wins);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskUsedAsValue
    );
}

#[test]
fn test_plan_refuses_a_mask_as_wide_as_neither_arm() {
    let mut body = Body::new();
    let narrow = body.load(SOURCE, 0, I8);
    let other = body.load(OTHER_SOURCE, 0, I8);
    let wins = body.compare(CompareOp::Gt, narrow, other, I8);
    let a = body.load(SOURCE, 0, I32);
    let b = body.load(OTHER_SOURCE, 0, I32);
    let chosen = body.select(wins, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskWidthMismatch
    );
}

/// `d[i] = c[i] > 0 ? a[i] : 0`: the arm's load is nowhere else in the
/// iteration, so evaluating it for a skipped lane could touch unowned memory.
#[test]
fn test_plan_refuses_an_arm_load_nothing_else_reaches() {
    let mut body = Body::new();
    let c = body.load(SOURCE, 0, I32);
    let zero = body.node(Expr::Invariant, I32);
    let positive = body.compare(CompareOp::Gt, c, zero, I32);
    let a = body.load(OTHER_SOURCE, 0, I32);
    let chosen = body.select(positive, a, zero, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::ArmLoadsSpeculatively
    );
}

#[test]
fn test_plan_accepts_an_arm_load_the_condition_also_reads() {
    let mut body = Body::new();
    let c = body.load(SOURCE, 0, I32);
    let zero = body.node(Expr::Invariant, I32);
    let positive = body.compare(CompareOp::Gt, c, zero, I32);
    let again = body.load(SOURCE, 0, I32);
    let chosen = body.select(positive, again, zero, I32);
    body.store(DESTINATION, chosen);
    let verdict = plan(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
    assert!(matches!(verdict, Verdict::Vectorise(_)));
}

// ── temporaries ───────────────────────────────────────────────────────────

#[test]
fn test_plan_a_temporary_read_after_its_definition_vectorises() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    body.stmts.push(Stmt::Let {
        temp: TempId(0),
        value: a,
    });
    let t = body.node(Expr::Temp(TempId(0)), I32);
    let doubled = body.binary(BinaryOp::Add, t, t, I32);
    body.store(DESTINATION, doubled);
    let verdict = plan(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
    assert!(matches!(verdict, Verdict::Vectorise(_)));
}

#[test]
fn test_plan_refuses_a_temporary_read_before_its_definition() {
    let mut body = Body::new();
    let t = body.node(Expr::Temp(TempId(0)), I32);
    body.store(DESTINATION, t);
    let a = body.load(SOURCE, 0, I32);
    body.stmts.push(Stmt::Let {
        temp: TempId(0),
        value: a,
    });
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::TemporaryNotDefined
    );
}

#[test]
fn test_plan_refuses_a_temporary_defined_twice() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    for _ in 0..2 {
        body.stmts.push(Stmt::Let {
            temp: TempId(0),
            value: a,
        });
    }
    body.store(DESTINATION, a);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::TemporaryNotDefined
    );
}

// ── fused multiply-add ────────────────────────────────────────────────────

/// `d[i] = a[i] * b[i] + c[i]` in floats.
fn axpy() -> Loop {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, F32);
    let b = body.load(OTHER_SOURCE, 0, F32);
    let c = body.load(DESTINATION + 1, 0, F32);
    let product = body.binary(BinaryOp::Mul, a, b, F32);
    let sum = body.binary(BinaryOp::Add, product, c, F32);
    body.store(DESTINATION, sum);
    body.finish(Trip::Runtime)
}

#[test]
fn test_plan_fuses_a_float_multiply_add_when_the_contract_allows() {
    let fusing = Target {
        contraction: Contraction::Fuse,
        ..target(BASELINE_BITS)
    };
    let plan = plan_of(&axpy(), &fusing);
    assert_eq!(plan.fused.len(), 1);
    let fusion = plan.fused[0];
    assert_eq!(plan.fusion_of(fusion.add), Some(&fusion));
    assert_eq!(fusion.addend, ExprId(2));
}

#[test]
fn test_plan_keeps_a_float_multiply_add_apart_when_it_must_round_twice() {
    assert!(plan_of(&axpy(), &target(BASELINE_BITS)).fused.is_empty());
}

#[test]
fn test_plan_never_fuses_an_integer_multiply_add() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let b = body.load(OTHER_SOURCE, 0, I32);
    let product = body.binary(BinaryOp::Mul, a, b, I32);
    let sum = body.binary(BinaryOp::Add, product, a, I32);
    body.store(DESTINATION, sum);
    let fusing = Target {
        contraction: Contraction::Fuse,
        ..target(BASELINE_BITS)
    };
    let plan = plan_of(&body.finish(Trip::Runtime), &fusing);
    assert!(plan.fused.is_empty());
}

// ── bounds and guards ─────────────────────────────────────────────────────

#[test]
fn test_plan_refuses_a_bound_the_loop_writes_or_cannot_repeat() {
    for (bounds, expected) in [
        (Bounds::WrittenByLoop, Refusal::BoundWrittenByLoop),
        (Bounds::NotDuplicable, Refusal::BoundNotDuplicable),
    ] {
        let mut described = zip_map(Trip::Runtime);
        described.bounds = bounds;
        assert_eq!(refusal_of(&described, &target(BASELINE_BITS)), expected);
    }
}

fn guarded_copy(start: Start, offset: i128) -> Loop {
    let mut body = Body::new();
    let a = body.guarded_load(SOURCE, offset, I32);
    body.store(DESTINATION, a);
    let mut described = body.finish(Trip::Runtime);
    described.start = start;
    described
}

#[test]
fn test_plan_a_guarded_access_is_restated_once_from_a_literal_start() {
    let plan = plan_of(&guarded_copy(Start::Literal(0), 0), &target(BASELINE_BITS));
    assert_eq!(plan.guards.start, 0);
    assert_eq!(
        plan.guards.accesses,
        vec![OwedAccess {
            buffer: BufferId(SOURCE),
            stride: 1,
            offset: 0,
        }]
    );
}

#[test]
fn test_plan_refuses_a_guarded_access_from_an_unknown_start() {
    assert_eq!(
        refusal_of(&guarded_copy(Start::Unknown, 0), &target(BASELINE_BITS)),
        Refusal::StartNotNonNegativeLiteral
    );
}

#[test]
fn test_plan_refuses_a_guarded_access_whose_offset_reaches_below_zero() {
    let mut described = guarded_copy(Start::Literal(0), -1);
    described.distinct.push(DistinctPair {
        first: BufferId(SOURCE),
        second: BufferId(DESTINATION),
    });
    assert_eq!(
        refusal_of(&described, &target(BASELINE_BITS)),
        Refusal::StartNotNonNegativeLiteral
    );
}

#[test]
fn test_plan_an_unguarded_loop_owes_nothing_from_an_unknown_start() {
    let mut described = zip_map(Trip::Runtime);
    described.start = Start::Unknown;
    let plan = plan_of(&described, &target(BASELINE_BITS));
    assert!(plan.guards.accesses.is_empty());
}

// ── interleaved records ───────────────────────────────────────────────────

/// Elements in one record of the interleaved image the fixtures read.
const RECORD: i128 = 3;

/// `plane[k][i] = image[3 * i + member_k]` for each member: the planes come out
/// of one interleaved buffer. With `distinct`, the image is proven apart from
/// every plane.
fn deinterleave(members: &[i128], distinct: bool) -> Loop {
    let mut body = Body::new();
    let mut planes = Vec::new();
    for (position, member) in members.iter().enumerate() {
        let plane = DESTINATION + u32::try_from(position).expect("a few planes");
        let loaded = body.member_load(SOURCE, RECORD, *member, I32);
        body.store(plane, loaded);
        planes.push(plane);
    }
    let mut described = body.finish(Trip::Runtime);
    if distinct {
        described.distinct = planes
            .into_iter()
            .map(|plane| DistinctPair {
                first: BufferId(SOURCE),
                second: BufferId(plane),
            })
            .collect();
    }
    described
}

#[test]
fn test_plan_a_whole_record_read_at_a_stride_vectorises() {
    let verdict = plan(&deinterleave(&[0, 1, 2], true), &target(BASELINE_BITS));
    assert!(matches!(verdict, Verdict::Vectorise(_)));
}

/// A group whose members are read in any order, a member twice included, is
/// the same record.
#[test]
fn test_plan_a_record_group_does_not_depend_on_the_order_of_its_members() {
    let verdict = plan(&deinterleave(&[2, 0, 1, 1], true), &target(BASELINE_BITS));
    assert!(matches!(verdict, Verdict::Vectorise(_)));
}

#[test]
fn test_plan_a_record_with_a_member_missing_refuses() {
    assert_eq!(
        refusal_of(&deinterleave(&[0, 2], true), &target(BASELINE_BITS)),
        Refusal::InterleaveGroupHasGap
    );
}

#[test]
fn test_plan_a_member_outside_the_record_refuses() {
    assert_eq!(
        refusal_of(&deinterleave(&[0, 1, 3], true), &target(BASELINE_BITS)),
        Refusal::InterleaveOffsetOutsideStride
    );
}

#[test]
fn test_plan_a_record_buffer_that_may_be_a_destination_refuses() {
    assert_eq!(
        refusal_of(&deinterleave(&[0, 1, 2], false), &target(BASELINE_BITS)),
        Refusal::InterleavedBufferMayBeWritten
    );
}

/// The image is read at a stride and written back at the induction: no proof
/// separates a buffer from itself.
#[test]
fn test_plan_a_record_buffer_the_body_stores_into_refuses() {
    let mut body = Body::new();
    for member in 0..RECORD {
        let loaded = body.member_load(SOURCE, RECORD, member, I32);
        body.store(SOURCE, loaded);
    }
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::InterleavedBufferMayBeWritten
    );
}

#[test]
fn test_plan_a_store_at_a_stride_refuses() {
    let mut body = Body::new();
    let loaded = body.load(SOURCE, 0, I32);
    body.stmts.push(Stmt::Store {
        access: strided_access(DESTINATION, RECORD, 0, GuardOwed::Nothing),
        value: loaded,
    });
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::NonUnitStride
    );
}

/// A body that only reduces writes nothing a record read could miss, so no
/// distinctness is asked of it.
#[test]
fn test_plan_a_reduction_over_whole_records_needs_no_distinct_buffer() {
    let mut body = Body::new();
    for member in 0..RECORD {
        let loaded = body.member_load(SOURCE, RECORD, member, I32);
        body.reduce(
            u32::try_from(member).expect("a member"),
            ReduceOp::Add,
            loaded,
        );
    }
    let verdict = plan(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
    assert!(matches!(verdict, Verdict::Vectorise(_)));
}

/// Replaying an iteration reads the same record again, which is why the final
/// overlapping vector stays available over distinct buffers.
#[test]
fn test_plan_records_over_distinct_buffers_keep_the_overlapping_final_vector() {
    let mut described = deinterleave(&[0, 1, 2], true);
    described.residual = Residual::MayOverlap;
    let plan = plan_of(&described, &target(BASELINE_BITS));
    assert_eq!(plan.tail, Tail::Overlap(OverlapEntry::WhenRoom));
}

/// The guard of a member restates against the record: the plan names the
/// stride, so the caller can walk the record's end, not the element's.
#[test]
fn test_plan_a_guarded_record_member_is_restated_at_its_stride() {
    let mut body = Body::new();
    for member in 0..RECORD {
        let access = strided_access(SOURCE, RECORD, member, GuardOwed::Precheck);
        let loaded = body.node(Expr::Load(access), I32);
        body.store(
            DESTINATION + u32::try_from(member).expect("a member"),
            loaded,
        );
    }
    let mut described = body.finish(Trip::Runtime);
    described.distinct = (0..RECORD)
        .map(|member| DistinctPair {
            first: BufferId(SOURCE),
            second: BufferId(DESTINATION + u32::try_from(member).expect("a member")),
        })
        .collect();
    let plan = plan_of(&described, &target(BASELINE_BITS));
    let strides: Vec<(u32, i64)> = plan
        .guards
        .accesses
        .iter()
        .map(|owed| (owed.stride, owed.offset))
        .collect();
    assert_eq!(strides, vec![(3, 0), (3, 1), (3, 2)]);
}

// ── a match as a chain of selects ─────────────────────────────────────────

/// `d[i] = match k[i] { 0 => x, 1 => y, _ => z }` as the entry door
/// describes it: the first arm that matches wins, so each arm is the
/// `taken` side of a select whose `otherwise` is the arms after it.
fn match_chain(key_lane: Lane) -> Loop {
    let mut body = Body::new();
    let key = body.load(SOURCE, 0, key_lane);
    let zero = body.node(Expr::Invariant, key_lane);
    let one = body.node(Expr::Invariant, key_lane);
    let first = body.node(Expr::Invariant, I32);
    let second = body.node(Expr::Invariant, I32);
    let fallback = body.node(Expr::Invariant, I32);
    let is_zero = body.compare(CompareOp::Eq, key, zero, key_lane);
    let is_one = body.compare(CompareOp::Eq, key, one, key_lane);
    let rest = body.select(is_one, second, fallback, I32);
    let chosen = body.select(is_zero, first, rest, I32);
    body.store(DESTINATION, chosen);
    body.finish(Trip::Runtime)
}

#[test]
fn test_plan_a_chain_of_selects_over_one_key_vectorises() {
    let verdict = plan(&match_chain(I32), &target(BASELINE_BITS));
    assert!(matches!(verdict, Verdict::Vectorise(_)));
}

/// A key narrower than the arms would need a mask of another width than the
/// values it selects between.
#[test]
fn test_plan_a_chain_whose_key_is_narrower_than_its_arms_refuses() {
    assert_eq!(
        refusal_of(&match_chain(I8), &target(BASELINE_BITS)),
        Refusal::MaskWidthMismatch
    );
}

// ── the claim about a lane index ──────────────────────────────────────────

/// `d[i] = s[i + offset]` over `trip`, the read guarded.
fn guarded_shift(trip: Trip, offset: i128, start: Start) -> Loop {
    let mut described = guarded_copy(start, offset);
    described.trip = trip;
    described.distinct.push(DistinctPair {
        first: BufferId(SOURCE),
        second: BufferId(DESTINATION),
    });
    described
}

#[test]
fn test_plan_a_guarded_access_claims_its_lane_index_exact() {
    let plan = plan_of(
        &guarded_shift(Trip::Runtime, 0, Start::Literal(0)),
        &target(BASELINE_BITS),
    );
    assert_eq!(
        plan.index_wrap(BufferId(SOURCE), 0),
        Some(IndexWrap::NoWrap)
    );
}

/// The store of the same loop carried no guard, so nothing is claimed about it.
#[test]
fn test_plan_an_unguarded_access_claims_nothing() {
    let plan = plan_of(
        &guarded_shift(Trip::Runtime, 0, Start::Literal(0)),
        &target(BASELINE_BITS),
    );
    assert_eq!(plan.index_wrap(BufferId(DESTINATION), 0), None);
    let bare = plan_of(&zip_map(Trip::Runtime), &target(BASELINE_BITS));
    assert!(bare.exact.is_empty());
}

#[test]
fn test_plan_an_access_proven_by_a_literal_span_claims_its_lane_index_exact() {
    let mut body = Body::new();
    let proven = Access {
        guard: GuardOwed::Proven,
        ..access(SOURCE, 0, GuardOwed::Nothing)
    };
    let loaded = body.node(Expr::Load(proven), I32);
    body.store(DESTINATION, loaded);
    let plan = plan_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
    assert!(plan.guards.accesses.is_empty());
    assert_eq!(
        plan.index_wrap(BufferId(SOURCE), 0),
        Some(IndexWrap::NoWrap)
    );
}

/// An offset ahead of the induction can leave the counter's type when the end
/// is only known at run time, so only a literal trip count backs the claim.
#[test]
fn test_plan_a_positive_offset_claims_only_over_a_literal_trip_count() {
    let runtime = plan_of(
        &guarded_shift(Trip::Runtime, 1, Start::Literal(0)),
        &target(BASELINE_BITS),
    );
    assert_eq!(runtime.index_wrap(BufferId(SOURCE), 1), None);
    let literal = plan_of(
        &guarded_shift(Trip::Constant(100), 1, Start::Literal(0)),
        &target(BASELINE_BITS),
    );
    assert_eq!(
        literal.index_wrap(BufferId(SOURCE), 1),
        Some(IndexWrap::NoWrap)
    );
}

#[test]
fn test_plan_a_negative_offset_claims_signed_exactness_only() {
    let plan = plan_of(
        &guarded_shift(Trip::Runtime, -1, Start::Literal(1)),
        &target(BASELINE_BITS),
    );
    assert_eq!(
        plan.index_wrap(BufferId(SOURCE), -1),
        Some(IndexWrap::NoSignedWrap)
    );
}

#[test]
fn test_plan_a_counter_that_is_not_signed_claims_nothing() {
    let mut described = guarded_shift(Trip::Runtime, 0, Start::Literal(0));
    described.counter = Counter::Other;
    let plan = plan_of(&described, &target(BASELINE_BITS));
    assert!(plan.exact.is_empty());
}

/// The guard starts where the *lowest* guarded index is, so a start of one
/// with an access at `-1` sits exactly on zero and is admitted; a rule that
/// refused the boundary would leave a loop scalar that needs no refusal.
#[test]
fn test_plan_a_guard_whose_lowest_index_is_exactly_zero_starts_there() {
    let plan = plan_of(
        &guarded_shift(Trip::Runtime, -1, Start::Literal(1)),
        &target(BASELINE_BITS),
    );
    assert_eq!(plan.guards.start, 1);
    assert_eq!(
        plan.guards.accesses,
        vec![OwedAccess {
            buffer: BufferId(SOURCE),
            stride: 1,
            offset: -1,
        }]
    );
}

/// A load at a negative offset from an `i8` counter: `-128` is the counter's
/// floor, where `0 + -128` cannot overflow, and `-129` is one below it, where
/// the sum can.
/// The exactness claim moves the addition under `nsw`, so the boundary is
/// load-bearing in both directions.
fn proven_shift_in_i8(offset: i128) -> Loop {
    let mut body = Body::new();
    let proven = Access {
        guard: GuardOwed::Proven,
        ..access(SOURCE, offset, GuardOwed::Nothing)
    };
    let loaded = body.node(Expr::Load(proven), I8);
    body.store(DESTINATION, loaded);
    let mut described = body.finish(Trip::Runtime);
    described.counter = Counter::Signed { bits: 8 };
    described.distinct.push(DistinctPair {
        first: BufferId(SOURCE),
        second: BufferId(DESTINATION),
    });
    described
}

#[test]
fn test_plan_a_negative_offset_claim_stops_at_the_counter_floor() {
    let on_the_floor = plan_of(&proven_shift_in_i8(-128), &target(BASELINE_BITS));
    assert_eq!(
        on_the_floor.index_wrap(BufferId(SOURCE), -128),
        Some(IndexWrap::NoSignedWrap)
    );
    let one_below = plan_of(&proven_shift_in_i8(-129), &target(BASELINE_BITS));
    assert_eq!(one_below.index_wrap(BufferId(SOURCE), -129), None);
}

/// A comparison produces a mask, and a mask may only be selected over: a
/// second comparison consuming one would compare the mask's bit pattern.
#[test]
fn test_plan_refuses_a_comparison_consumed_by_another_comparison() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let b = body.load(OTHER_SOURCE, 0, I32);
    let c = body.load(DESTINATION + 1, 0, I32);
    let other = body.load(DESTINATION + 2, 0, I32);
    let first = body.compare(CompareOp::Gt, a, b, I32);
    let second = body.compare(CompareOp::Lt, c, other, I32);
    let both = body.compare(CompareOp::Eq, first, second, I32);
    body.store(DESTINATION, both);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskUsedAsValue
    );
}

/// The same rule on the other door: an arm of a select.
#[test]
fn test_plan_refuses_a_comparison_used_as_a_select_arm() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let b = body.load(OTHER_SOURCE, 0, I32);
    let c = body.load(DESTINATION + 1, 0, I32);
    let other = body.load(DESTINATION + 2, 0, I32);
    let condition = body.compare(CompareOp::Gt, a, b, I32);
    let arm = body.compare(CompareOp::Lt, c, other, I32);
    let chosen = body.select(condition, arm, a, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskUsedAsValue
    );
}

/// An arm load at the destination's own index is reachable by the store the
/// same body writes, so evaluating it for a skipped lane touches an element
/// the iteration reaches anyway; only a load nothing else reaches is refused.
#[test]
fn test_plan_accepts_an_arm_load_at_the_store_destination() {
    let mut body = Body::new();
    let c = body.load(SOURCE, 0, I32);
    let zero = body.node(Expr::Invariant, I32);
    let positive = body.compare(CompareOp::Gt, c, zero, I32);
    let current = body.load(DESTINATION, 0, I32);
    let chosen = body.select(positive, current, zero, I32);
    body.store(DESTINATION, chosen);
    let verdict = plan(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
    assert!(matches!(verdict, Verdict::Vectorise(_)));
}

// ── the bounded walks and the guard extent ────────────────────────────────

const SHALLOW_DAG_LEVELS: u32 = 8;
const DEEP_DAG_LEVELS: u32 = 40;
const RECORD_STRIDE: u32 = 3;
const MEMBER_INSIDE_RECORD: i64 = 1;
const MEMBER_BELOW_RECORD: i64 = -1;
const MEMBER_AT_RECORD_END: i64 = 3;

/// A shift whose count is a layered sum: each level reads the one below it
/// twice, so a walk that follows every path visits `2^levels` nodes.
fn shared_dag_shift_loop(levels: u32) -> Loop {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let mut count = body.node(Expr::Invariant, I32);
    for _ in 0..levels {
        count = body.binary(BinaryOp::Add, count, count, I32);
    }
    let shifted = body.binary(BinaryOp::ShiftLeft, a, count, I32);
    body.store(DESTINATION, shifted);
    body.finish(Trip::Runtime)
}

#[test]
fn test_plan_shallow_shared_dag_shift_count_still_vectorises() {
    plan_of(
        &shared_dag_shift_loop(SHALLOW_DAG_LEVELS),
        &target(BASELINE_BITS),
    );
}

#[test]
fn test_plan_deep_shared_dag_shift_count_refuses_too_large() {
    assert_eq!(
        refusal_of(
            &shared_dag_shift_loop(DEEP_DAG_LEVELS),
            &target(BASELINE_BITS)
        ),
        Refusal::TooLarge
    );
}

fn owed_member(offset: i64) -> OwedAccess {
    OwedAccess {
        buffer: BufferId(SOURCE),
        stride: RECORD_STRIDE,
        offset,
    }
}

#[test]
fn test_elements_read_member_inside_record_reaches_the_last_element() {
    assert_eq!(
        owed_member(MEMBER_INSIDE_RECORD).elements_read(),
        RECORD_STRIDE - 1
    );
}

#[test]
fn test_elements_read_member_below_record_answers_the_whole_record() {
    assert_eq!(
        owed_member(MEMBER_BELOW_RECORD).elements_read(),
        RECORD_STRIDE
    );
}

#[test]
fn test_elements_read_member_at_record_end_answers_the_whole_record() {
    assert_eq!(
        owed_member(MEMBER_AT_RECORD_END).elements_read(),
        RECORD_STRIDE
    );
}

#[test]
fn test_elements_read_extreme_offsets_answer_the_whole_record_without_overflow() {
    assert_eq!(owed_member(i64::MIN).elements_read(), RECORD_STRIDE);
    assert_eq!(owed_member(i64::MAX).elements_read(), RECORD_STRIDE);
}

#[test]
fn test_elements_read_zero_stride_answers_the_one_element() {
    let access = OwedAccess {
        buffer: BufferId(SOURCE),
        stride: 0,
        offset: 0,
    };
    assert_eq!(access.elements_read(), 1);
}

#[test]
fn test_chunk_a_plan_with_a_huge_lane_and_accumulator_product_does_not_saturate() {
    let plan = Plan {
        lanes: u32::MAX,
        tail: Tail::Scalar,
        accumulators: 2,
        cleanup: Cleanup::Needed,
        fused: Vec::new(),
        guards: Guards {
            start: 0,
            accesses: Vec::new(),
        },
        exact: Vec::new(),
        masks: Masks::default(),
    };
    assert_eq!(plan.chunk(), u64::from(u32::MAX) * 2);
}

// ── masks: tests joined, negated and named ────────────────────────────────

const OPERAND_COUNT: u32 = 3;

/// The loads `a[i]`, `b[i]` and the zero a test compares against.
fn operands(body: &mut Body) -> (ExprId, ExprId, ExprId) {
    let a = body.load(SOURCE, 0, I32);
    let b = body.load(OTHER_SOURCE, 0, I32);
    let zero = body.node(Expr::Invariant, I32);
    (a, b, zero)
}

/// `d[i] = (a[i] > b[i]) <op> (b[i] > 0) ? a[i] : b[i]`.
fn joined_select(op: MaskOp) -> Body {
    let mut body = Body::new();
    let (a, b, zero) = operands(&mut body);
    let first = body.compare(CompareOp::Gt, a, b, I32);
    let second = body.compare(CompareOp::Gt, b, zero, I32);
    let both = body.mask_join(op, first, second, I32);
    let chosen = body.select(both, a, b, I32);
    body.store(DESTINATION, chosen);
    body
}

#[test]
fn test_plan_select_over_a_conjunction_of_masks_vectorises() {
    let described = joined_select(MaskOp::And).finish(Trip::Runtime);
    let plan = plan_of(&described, &target(BASELINE_BITS));

    let join = ExprId(OPERAND_COUNT + 2);
    assert!(plan.is_mask(join));
    assert!(!plan.is_mask(ExprId(0)));
    assert!(!plan.is_mask(ExprId(OPERAND_COUNT + 3)));
}

#[test]
fn test_plan_select_over_a_disjunction_of_masks_vectorises() {
    let described = joined_select(MaskOp::Or).finish(Trip::Runtime);
    assert!(matches!(
        plan(&described, &target(BASELINE_BITS)),
        Verdict::Vectorise(_)
    ));
}

#[test]
fn test_plan_select_over_a_negated_mask_vectorises() {
    let mut body = Body::new();
    let (a, b, _) = operands(&mut body);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    let loses = body.mask_not(wins, I32);
    let chosen = body.select(loses, a, b, I32);
    body.store(DESTINATION, chosen);
    assert!(matches!(
        plan(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Verdict::Vectorise(_)
    ));
}

/// `let m = a[i] > b[i]; d[i] = m ? a[i] : b[i]; e[i] = m ? b[i] : a[i]`.
#[test]
fn test_plan_a_named_mask_read_by_two_selects_vectorises() {
    let mut body = Body::new();
    let (a, b, _) = operands(&mut body);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    let named = body.bind(0, wins, I32);
    let first = body.select(named, a, b, I32);
    body.store(DESTINATION, first);
    let again = body.node(Expr::Temp(TempId(0)), I32);
    let second = body.select(again, b, a, I32);
    body.store(DESTINATION + 1, second);

    let plan = plan_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
    assert!(plan.is_mask(named));
    assert!(plan.is_mask(again));
}

/// `let m = a[i] > b[i]; d[i] = m && b[i] > 0 ? a[i] : b[i]`.
#[test]
fn test_plan_a_named_mask_joins_another_test() {
    let mut body = Body::new();
    let (a, b, zero) = operands(&mut body);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    let named = body.bind(0, wins, I32);
    let positive = body.compare(CompareOp::Gt, b, zero, I32);
    let both = body.mask_join(MaskOp::And, named, positive, I32);
    let chosen = body.select(both, a, b, I32);
    body.store(DESTINATION, chosen);
    assert!(matches!(
        plan(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Verdict::Vectorise(_)
    ));
}

/// `let m = a[i] > b[i] && b[i] > 0` names the joined mask itself.
#[test]
fn test_plan_a_named_conjunction_is_a_mask() {
    let mut body = Body::new();
    let (a, b, zero) = operands(&mut body);
    let first = body.compare(CompareOp::Gt, a, b, I32);
    let second = body.compare(CompareOp::Gt, b, zero, I32);
    let both = body.mask_join(MaskOp::And, first, second, I32);
    let named = body.bind(0, both, I32);
    let chosen = body.select(named, a, b, I32);
    body.store(DESTINATION, chosen);

    let plan = plan_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS));
    assert!(plan.is_mask(named));
}

#[test]
fn test_plan_refuses_a_named_mask_stored_as_a_value() {
    let mut body = Body::new();
    let (a, b, _) = operands(&mut body);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    let named = body.bind(0, wins, I32);
    body.store(DESTINATION, named);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskUsedAsValue
    );
}

#[test]
fn test_plan_refuses_a_named_mask_used_as_an_arm() {
    let mut body = Body::new();
    let (a, b, _) = operands(&mut body);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    let named = body.bind(0, wins, I32);
    let other = body.compare(CompareOp::Lt, a, b, I32);
    let chosen = body.select(other, named, a, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskUsedAsValue
    );
}

#[test]
fn test_plan_refuses_a_joined_mask_used_as_a_value() {
    let mut body = Body::new();
    let (a, b, zero) = operands(&mut body);
    let first = body.compare(CompareOp::Gt, a, b, I32);
    let second = body.compare(CompareOp::Gt, b, zero, I32);
    let both = body.mask_join(MaskOp::And, first, second, I32);
    let sum = body.binary(BinaryOp::Add, both, a, I32);
    body.store(DESTINATION, sum);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskUsedAsValue
    );
}

#[test]
fn test_plan_refuses_a_select_over_a_temporary_that_is_not_a_mask() {
    let mut body = Body::new();
    let (a, b, _) = operands(&mut body);
    let value = body.bind(0, a, I32);
    let chosen = body.select(value, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::SelectConditionNotAComparison
    );
}

#[test]
fn test_plan_refuses_a_join_of_a_mask_and_a_value() {
    let mut body = Body::new();
    let (a, b, _) = operands(&mut body);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    let both = body.mask_join(MaskOp::And, wins, a, I32);
    let chosen = body.select(both, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MalformedDescription
    );
}

#[test]
fn test_plan_refuses_a_join_of_masks_of_two_widths() {
    let mut body = Body::new();
    let (a, b, _) = operands(&mut body);
    let narrow = body.load(SOURCE, 0, I8);
    let other = body.load(OTHER_SOURCE, 0, I8);
    let first = body.compare(CompareOp::Gt, a, b, I32);
    let second = body.compare(CompareOp::Gt, narrow, other, I8);
    let both = body.mask_join(MaskOp::And, first, second, I32);
    let chosen = body.select(both, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskWidthMismatch
    );
}

#[test]
fn test_plan_refuses_a_negation_that_changes_the_lane() {
    let mut body = Body::new();
    let (a, b, _) = operands(&mut body);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    let loses = body.mask_not(wins, U32);
    let chosen = body.select(loses, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MixedLanes
    );
}

#[test]
fn test_plan_refuses_a_mask_that_names_a_later_node() {
    let mut body = Body::new();
    let (a, b, _) = operands(&mut body);
    let forward = ExprId(OPERAND_COUNT + 5);
    let loses = body.mask_not(forward, I32);
    let chosen = body.select(loses, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MalformedDescription
    );
}

/// `a[i] > 0 && b[i] > 0 ? 1 : 2` reads `b` for lanes where `a[i] > 0` is
/// false, which the scalar loop skips: only the right clause reads it.
#[test]
fn test_plan_refuses_a_load_only_the_right_clause_reads() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let right = body.load(OTHER_SOURCE, 0, I32);
    let zero = body.node(Expr::Invariant, I32);
    let first = body.compare(CompareOp::Gt, a, zero, I32);
    let second = body.compare(CompareOp::Gt, right, zero, I32);
    let both = body.mask_join(MaskOp::And, first, second, I32);
    let chosen = body.select(both, a, zero, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::ArmLoadsSpeculatively
    );
}

#[test]
fn test_plan_refuses_a_load_only_the_right_of_a_disjunction_reads() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let right = body.load(OTHER_SOURCE, 0, I32);
    let zero = body.node(Expr::Invariant, I32);
    let first = body.compare(CompareOp::Gt, a, zero, I32);
    let second = body.compare(CompareOp::Gt, right, zero, I32);
    let either = body.mask_join(MaskOp::Or, first, second, I32);
    let chosen = body.select(either, a, zero, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::ArmLoadsSpeculatively
    );
}

#[test]
fn test_plan_refuses_a_named_mask_whose_right_clause_alone_reads_a_buffer() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    let right = body.load(OTHER_SOURCE, 0, I32);
    let zero = body.node(Expr::Invariant, I32);
    let first = body.compare(CompareOp::Gt, a, zero, I32);
    let second = body.compare(CompareOp::Gt, right, zero, I32);
    let both = body.mask_join(MaskOp::And, first, second, I32);
    let named = body.bind(0, both, I32);
    let chosen = body.select(named, a, zero, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::ArmLoadsSpeculatively
    );
}

/// The left clause is evaluated for every lane, so what it reads is what the
/// arm may read too: only the right clause is speculative.
#[test]
fn test_plan_accepts_an_arm_load_the_left_clause_reads() {
    let mut body = Body::new();
    let left = body.load(SOURCE, 0, I32);
    let zero = body.node(Expr::Invariant, I32);
    let first = body.compare(CompareOp::Gt, left, zero, I32);
    let second = body.compare(CompareOp::Lt, zero, zero, I32);
    let both = body.mask_join(MaskOp::And, first, second, I32);
    let again = body.load(SOURCE, 0, I32);
    let chosen = body.select(both, again, zero, I32);
    body.store(DESTINATION, chosen);
    assert!(matches!(
        plan(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Verdict::Vectorise(_)
    ));
}

#[test]
fn test_plan_a_right_clause_load_the_left_one_also_reads_vectorises() {
    let described = joined_select(MaskOp::Or).finish(Trip::Runtime);
    assert!(matches!(
        plan(&described, &target(BASELINE_BITS)),
        Verdict::Vectorise(_)
    ));
}

// ── masks: the corners ────────────────────────────────────────────────────

/// The comparison `a[i] > b[i]` over fresh loads, and the two loads.
fn wins_over(body: &mut Body) -> (ExprId, ExprId, ExprId) {
    let (a, b, _) = operands(body);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    (wins, a, b)
}

fn vectorises(body: Body) -> bool {
    matches!(
        plan(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Verdict::Vectorise(_)
    )
}

#[test]
fn test_plan_a_double_negation_of_a_mask_vectorises() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    let once = body.mask_not(wins, I32);
    let twice = body.mask_not(once, I32);
    let chosen = body.select(twice, a, b, I32);
    body.store(DESTINATION, chosen);
    assert!(vectorises(body));
}

/// A chain has no ceiling: each clause is one more node, not a copy of the arms.
#[test]
fn test_plan_a_chain_of_two_hundred_clauses_vectorises() {
    const CLAUSES: usize = 200;
    let mut body = Body::new();
    let (mut joined, a, b) = wins_over(&mut body);
    for _ in 0..CLAUSES {
        let zero = body.node(Expr::Invariant, I32);
        let next = body.compare(CompareOp::Gt, a, zero, I32);
        joined = body.mask_join(MaskOp::And, joined, next, I32);
    }
    let chosen = body.select(joined, a, b, I32);
    body.store(DESTINATION, chosen);
    assert!(vectorises(body));
}

/// Each layer reads the one below twice, so the paths to the bottom double: the
/// bounded walk refuses, it does not run for ever.
#[test]
fn test_plan_a_mask_built_as_layered_sharing_is_refused_not_walked() {
    const LAYERS: usize = 40;
    let mut body = Body::new();
    let (mut joined, a, b) = wins_over(&mut body);
    for _ in 0..LAYERS {
        joined = body.mask_join(MaskOp::Or, joined, joined, I32);
    }
    let chosen = body.select(joined, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::TooLarge
    );
}

#[test]
fn test_plan_a_mask_of_a_signed_and_an_unsigned_comparison_vectorises() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    let unsigned_a = body.load(SOURCE, 0, U32);
    let unsigned_b = body.load(OTHER_SOURCE, 0, U32);
    let above = body.compare(CompareOp::Gt, unsigned_a, unsigned_b, U32);
    let both = body.mask_join(MaskOp::And, wins, above, I32);
    let chosen = body.select(both, a, b, I32);
    body.store(DESTINATION, chosen);
    assert!(vectorises(body));
}

#[test]
fn test_plan_a_mask_of_a_float_and_an_integer_comparison_of_one_width_vectorises() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    let x = body.load(SOURCE, 0, F32);
    let y = body.load(OTHER_SOURCE, 0, F32);
    let below = body.compare(CompareOp::Lt, x, y, F32);
    let both = body.mask_join(MaskOp::Or, wins, below, I32);
    let chosen = body.select(both, a, b, I32);
    body.store(DESTINATION, chosen);
    assert!(vectorises(body));
}

#[test]
fn test_plan_a_select_between_floats_under_a_joined_integer_mask_vectorises() {
    let mut body = Body::new();
    let (wins, _, _) = wins_over(&mut body);
    let other = body.compare(CompareOp::Lt, ExprId(0), ExprId(1), I32);
    let both = body.mask_join(MaskOp::And, wins, other, I32);
    let x = body.load(SOURCE, 0, F32);
    let y = body.load(OTHER_SOURCE, 0, F32);
    let chosen = body.select(both, x, y, F32);
    body.store(DESTINATION, chosen);
    assert!(vectorises(body));
}

#[test]
fn test_plan_refuses_a_mask_reduced_into_an_accumulator() {
    let mut body = Body::new();
    let (wins, _, _) = wins_over(&mut body);
    let named = body.bind(0, wins, I32);
    body.reduce(0, ReduceOp::Add, named);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskUsedAsValue
    );
}

#[test]
fn test_plan_refuses_a_mask_added_to_a_value() {
    let mut body = Body::new();
    let (wins, a, _) = wins_over(&mut body);
    let sum = body.binary(BinaryOp::Add, a, wins, I32);
    body.store(DESTINATION, sum);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskUsedAsValue
    );
}

#[test]
fn test_plan_refuses_a_mask_temporary_negated_as_a_number() {
    let mut body = Body::new();
    let (wins, a, _) = wins_over(&mut body);
    let named = body.bind(0, wins, I32);
    let negated = body.node(
        Expr::Unary {
            op: UnaryOp::Negate,
            operand: named,
        },
        I32,
    );
    let sum = body.binary(BinaryOp::Add, a, negated, I32);
    body.store(DESTINATION, sum);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskUsedAsValue
    );
}

#[test]
fn test_plan_refuses_a_mask_temporary_read_before_its_definition() {
    let mut body = Body::new();
    let (_, a, b) = wins_over(&mut body);
    let early = body.node(Expr::Temp(TempId(0)), I32);
    let chosen = body.select(early, a, b, I32);
    body.store(DESTINATION, chosen);
    let wins = body.compare(CompareOp::Gt, a, b, I32);
    body.stmts.push(Stmt::Let {
        temp: TempId(0),
        value: wins,
    });
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::SelectConditionNotAComparison
    );
}

#[test]
fn test_plan_refuses_a_mask_temporary_defined_twice() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    for _ in 0..2 {
        body.stmts.push(Stmt::Let {
            temp: TempId(0),
            value: wins,
        });
    }
    let named = body.node(Expr::Temp(TempId(0)), I32);
    let chosen = body.select(named, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::TemporaryNotDefined
    );
}

/// The temporary is read in a lane the `let` did not bind it in.
#[test]
fn test_plan_refuses_a_mask_temporary_read_in_another_lane() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    body.stmts.push(Stmt::Let {
        temp: TempId(0),
        value: wins,
    });
    let misread = body.node(Expr::Temp(TempId(0)), U32);
    let chosen = body.select(misread, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MalformedDescription
    );
}

#[test]
fn test_plan_refuses_a_named_mask_as_wide_as_neither_arm() {
    let mut body = Body::new();
    let narrow = body.load(SOURCE, 0, I8);
    let other = body.load(OTHER_SOURCE, 0, I8);
    let wins = body.compare(CompareOp::Gt, narrow, other, I8);
    let named = body.bind(0, wins, I8);
    let a = body.load(SOURCE, 0, I32);
    let b = body.load(OTHER_SOURCE, 0, I32);
    let chosen = body.select(named, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MaskWidthMismatch
    );
}

/// A trap inside a compared operand is as unreachable on a skipped lane as
/// anywhere: the mask does not licence it.
#[test]
fn test_plan_refuses_a_trapping_division_under_a_joined_mask() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    let divided = body.node(
        Expr::Binary {
            op: BinaryOp::Div,
            lhs: a,
            rhs: b,
            trap: TrapRisk::May,
        },
        I32,
    );
    let zero = body.node(Expr::Invariant, I32);
    let positive = body.compare(CompareOp::Gt, divided, zero, I32);
    let both = body.mask_join(MaskOp::And, wins, positive, I32);
    let chosen = body.select(both, a, b, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::MayTrap
    );
}

/// `a[i + 1]` read by a mask after the body stored `a[i]`: the vector chunk
/// stores a whole vector before it reads the next lane, which the scalar order
/// had not yet written.
#[test]
fn test_plan_refuses_a_mask_that_reads_what_an_earlier_store_wrote_ahead() {
    let mut body = Body::new();
    let a = body.load(SOURCE, 0, I32);
    body.store(SOURCE, a);
    let ahead = body.load(SOURCE, 1, I32);
    let zero = body.node(Expr::Invariant, I32);
    let positive = body.compare(CompareOp::Gt, ahead, zero, I32);
    let named = body.bind(0, positive, I32);
    let chosen = body.select(named, a, zero, I32);
    body.store(DESTINATION, chosen);
    assert_eq!(
        refusal_of(&body.finish(Trip::Runtime), &target(BASELINE_BITS)),
        Refusal::LoopCarriedDependence
    );
}

#[test]
fn test_plan_a_mask_read_by_two_selects_over_different_arms_vectorises() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    let named = body.bind(0, wins, I32);
    let first = body.select(named, a, b, I32);
    body.store(DESTINATION, first);
    let again = body.node(Expr::Temp(TempId(0)), I32);
    let negated = body.mask_not(again, I32);
    let second = body.select(negated, a, b, I32);
    body.store(DESTINATION + 1, second);
    assert!(vectorises(body));
}

#[test]
fn test_plan_a_mask_nested_as_the_condition_of_a_select_arm_vectorises() {
    let mut body = Body::new();
    let (wins, a, b) = wins_over(&mut body);
    let zero = body.node(Expr::Invariant, I32);
    let positive = body.compare(CompareOp::Gt, b, zero, I32);
    let inner = body.select(positive, a, b, I32);
    let outer = body.select(wins, inner, zero, I32);
    body.store(DESTINATION, outer);
    assert!(vectorises(body));
}

#[test]
fn test_plan_counts_the_masks_it_hands_back() {
    let described = joined_select(MaskOp::And).finish(Trip::Runtime);
    let plan = plan_of(&described, &target(BASELINE_BITS));
    let comparisons_and_the_join = 3;
    assert_eq!(plan.masks.count(), comparisons_and_the_join);
}

#[test]
fn test_masks_hold_nothing_for_an_id_that_names_no_node() {
    let described = joined_select(MaskOp::And).finish(Trip::Runtime);
    let plan = plan_of(&described, &target(BASELINE_BITS));
    assert!(!plan.is_mask(ExprId(u32::MAX)));
}
