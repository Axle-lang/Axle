//! The fold against `%`: the arithmetic of the rewritten HIR, evaluated by a
//! reference interpreter, compared with the remainder it replaces, and the gate
//! that keeps it out of the dividends where the two disagree.

use axle_common::IntKind;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ops::{ArithOp, BitOp, CmpOp};
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::verdict::ProvenRange;
use axle_interval::Interval;

use axle_hir::expr::{HirArithBinary, HirExpr, HirExprKind};
use axle_hir::program::NodeIdAllocator;
use axle_hir::visitor::HirVisitMut;

use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

use super::divisor::MersenneDivisor;
use super::MersenneFolder;

/// `2^31 - 1`, the divisor of the Park-Miller generator.
const PARK_MILLER_MODULUS: i128 = 2_147_483_647;
/// The shift `k` with `PARK_MILLER_MODULUS = 2^k - 1`.
const PARK_MILLER_SHIFT: u32 = 31;
/// The multiplier of the Park-Miller generator, `7^5`.
const PARK_MILLER_MULTIPLIER: i128 = 48_271;
/// The first node id the test allocator mints, far from the ids the hand-built
/// nodes carry.
const FIRST_FRESH_ID: u32 = 1_000;
/// A fixed seed for the pseudo-random walk.
const WALK_SEED: u64 = 0x9E37_79B9_7F4A_7C15;
/// How many pseudo-random dividends each divisor is checked against.
const WALK_LENGTH: usize = 4_000;
/// The shifts whose whole window `[0, 2^(2k) - 2]` is checked value by value.
const EXHAUSTIVE_SHIFTS: [u32; 7] = [2, 3, 4, 5, 6, 7, 8];
/// A dividend interval wide enough to admit anything the divisor permits.
const WHOLE_NONNEG: Interval = Interval::Range {
    lo: 0,
    hi: i128::MAX - 1,
};

fn node(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
}

fn literal(value: i128, ty: &HirType) -> HirExpr {
    node(ty.clone(), HirExprKind::IntLiteral(value))
}

fn dividend_local(ty: &HirType) -> HirExpr {
    node(ty.clone(), HirExprKind::Local(LocalId::new(0)))
}

fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr, ty: &HirType) -> HirExpr {
    let payload = HirArithBinary {
        op,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
        unified_ty: ty.clone(),
        signedness: ty.scalar_signedness(),
        div: Default::default(),
        exactness: Default::default(),
    };
    node(ty.clone(), HirExprKind::ArithBinary(payload))
}

/// `dividend % modulus`, with `proven` stamped on the dividend the way `range`
/// leaves it.
fn remainder(dividend: HirExpr, modulus: i128, ty: &HirType, proven: Option<Interval>) -> HirExpr {
    let mut site = arith(ArithOp::Mod, dividend, literal(modulus, ty), ty);
    if let (Some(interval), HirExprKind::ArithBinary(binary)) = (proven, &mut site.kind) {
        binary.div_mut().set_lhs_range(Stamped::new(
            ProvenRange::Proven(interval),
            PassId::Range,
            Reason::ProvenNonNegativeCount,
        ));
    }
    site
}

fn run_fold(site: &mut HirExpr) {
    let mut ids = NodeIdAllocator::new(FIRST_FRESH_ID);
    MersenneFolder { ids: &mut ids }.visit_expr(site);
}

fn is_remainder(expr: &HirExpr) -> bool {
    matches!(&expr.kind, HirExprKind::ArithBinary(b) if b.op == ArithOp::Mod)
}

/// `x % modulus` folded over a local, or `None` when the gate refused.
fn folded(modulus: i128, ty: &HirType, proven: Interval) -> Option<HirExpr> {
    let mut site = remainder(dividend_local(ty), modulus, ty, Some(proven));
    run_fold(&mut site);
    (!is_remainder(&site)).then_some(site)
}

/// The reference interpreter for the node kinds the fold emits. Arithmetic wraps
/// in `kind`, a shift is logical, a comparison reads the operand's signedness.
fn evaluate(expr: &HirExpr, x: i128, kind: IntKind) -> i128 {
    let window_mask = (1i128 << kind.bits()) - 1;
    match &expr.kind {
        HirExprKind::IntLiteral(value) => kind.wrap(*value),
        HirExprKind::Local(_) => x,
        HirExprKind::ArithBinary(b) => {
            let (l, r) = (evaluate(&b.lhs, x, kind), evaluate(&b.rhs, x, kind));
            match b.op {
                ArithOp::Add => kind.wrap(l + r),
                ArithOp::Sub => kind.wrap(l - r),
                ArithOp::Mul => kind.wrap(l * r),
                ArithOp::Div | ArithOp::Mod => panic!("the fold emits no division"),
            }
        }
        HirExprKind::BitBinary(b) => {
            let (l, r) = (evaluate(&b.lhs, x, kind), evaluate(&b.rhs, x, kind));
            match b.op {
                BitOp::And => kind.wrap(l & r),
                BitOp::Ushr => kind.wrap((l & window_mask) >> r),
                BitOp::Or | BitOp::Xor | BitOp::Shl | BitOp::Shr => {
                    panic!("the fold emits no such bit operation")
                }
            }
        }
        HirExprKind::CmpBinary(c) => {
            let (l, r) = (evaluate(&c.lhs, x, kind), evaluate(&c.rhs, x, kind));
            let (l, r) = match c.signedness {
                ScalarSignedness::Signed => (l, r),
                ScalarSignedness::Unsigned => (l & window_mask, r & window_mask),
            };
            match c.op {
                CmpOp::GreaterEq => i128::from(l >= r),
                CmpOp::Eq | CmpOp::NotEq | CmpOp::Less | CmpOp::LessEq | CmpOp::Greater => {
                    panic!("the fold emits no such comparison")
                }
            }
        }
        HirExprKind::Ternary(t) => {
            if evaluate(&t.cond, x, kind) != 0 {
                evaluate(&t.then_expr, x, kind)
            } else {
                evaluate(&t.else_expr, x, kind)
            }
        }
        _ => panic!("the fold emits no such node"),
    }
}

fn largest_exact(modulus: i128, kind: IntKind) -> i128 {
    MersenneDivisor::of_literal(modulus, kind)
        .expect("the test modulus is a Mersenne literal")
        .largest_exact_dividend()
}

fn next_walk_value(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn test_fold_equals_remainder_over_the_whole_window_for_small_shifts() {
    let ty = HirType::I64;
    for shift in EXHAUSTIVE_SHIFTS {
        let modulus = (1i128 << shift) - 1;
        let bound = largest_exact(modulus, IntKind::I64);
        let site = folded(modulus, &ty, Interval::range(0, bound))
            .expect("a dividend proven up to the bound is folded");
        for x in 0..=bound {
            assert_eq!(
                evaluate(&site, x, IntKind::I64),
                x % modulus,
                "x = {x}, M = {modulus}"
            );
        }
    }
}

#[test]
fn test_fold_is_wrong_exactly_one_past_the_window() {
    // The bound is tight: the value that follows it is the first the single
    // subtract cannot finish, so the gate's refusal there is not slack.
    let ty = HirType::I64;
    for shift in EXHAUSTIVE_SHIFTS.into_iter().chain([PARK_MILLER_SHIFT]) {
        let modulus = (1i128 << shift) - 1;
        let bound = largest_exact(modulus, IntKind::I64);
        let site = folded(modulus, &ty, Interval::range(0, bound))
            .expect("a dividend proven up to the bound is folded");
        let first_failure = bound + 1;
        assert_ne!(
            evaluate(&site, first_failure, IntKind::I64),
            first_failure % modulus,
            "M = {modulus}"
        );
    }
}

#[test]
fn test_fold_equals_remainder_at_the_boundaries_of_the_park_miller_divisor() {
    let ty = HirType::I64;
    let m = PARK_MILLER_MODULUS;
    let bound = largest_exact(m, IntKind::I64);
    let site = folded(m, &ty, Interval::range(0, bound))
        .expect("a dividend proven up to the bound is folded");
    let two_to_k = 1i128 << PARK_MILLER_SHIFT;
    let boundaries = [
        0,
        1,
        m - 1,
        m,
        m + 1,
        2 * m,
        2 * m + 1,
        two_to_k - 1,
        two_to_k,
        two_to_k + 1,
        m * two_to_k - 1,
        m * two_to_k,
        m * two_to_k + m - 1,
        bound - 1,
        bound,
        PARK_MILLER_MULTIPLIER * (m - 1),
    ];
    for x in boundaries {
        assert_eq!(evaluate(&site, x, IntKind::I64), x % m, "x = {x}");
    }
}

#[test]
fn test_fold_equals_remainder_on_a_pseudo_random_walk_through_the_window() {
    let ty = HirType::I64;
    let mut state = WALK_SEED;
    for modulus in [PARK_MILLER_MODULUS, (1i128 << 61) - 1, (1i128 << 13) - 1] {
        let bound = largest_exact(modulus, IntKind::I64);
        let site = folded(modulus, &ty, Interval::range(0, bound))
            .expect("a dividend proven up to the bound is folded");
        for _ in 0..WALK_LENGTH {
            let x = i128::from(next_walk_value(&mut state)) % (bound + 1);
            assert_eq!(
                evaluate(&site, x, IntKind::I64),
                x % modulus,
                "x = {x}, M = {modulus}"
            );
        }
    }
}

#[test]
fn test_fold_equals_remainder_over_the_whole_window_of_a_narrow_type() {
    // The intermediate sum has to fit the type: an unsigned 32-bit dividend up
    // to its maximum sums to `2^31`, which `u32` holds and `i32` would not, while
    // a signed one never exceeds the divisor.
    let m = PARK_MILLER_MODULUS;
    let unsigned = folded(m, &HirType::U32, Interval::range(0, IntKind::U32.max()))
        .expect("an unsigned 32-bit dividend sums to 2^31 and fits");
    for x in [0, 1, m - 1, m, m + 1, 2 * m, 2 * m + 1, IntKind::U32.max()] {
        assert_eq!(evaluate(&unsigned, x, IntKind::U32), x % m, "x = {x}");
    }
    let signed = folded(m, &HirType::I32, Interval::range(0, IntKind::I32.max()))
        .expect("a signed 32-bit dividend never exceeds the divisor and fits");
    for x in [0, 1, m - 1, m] {
        assert_eq!(evaluate(&signed, x, IntKind::I32), x % m, "x = {x}");
    }
}

#[test]
fn test_gate_admits_the_bound_and_refuses_one_past_it() {
    let ty = HirType::I64;
    let m = PARK_MILLER_MODULUS;
    let bound = largest_exact(m, IntKind::I64);
    assert!(folded(m, &ty, Interval::range(0, bound)).is_some());
    assert!(folded(m, &ty, Interval::range(0, bound + 1)).is_none());
}

#[test]
fn test_gate_refuses_a_dividend_that_may_be_negative() {
    let ty = HirType::I64;
    let m = PARK_MILLER_MODULUS;
    assert!(folded(m, &ty, Interval::range(-1, 10)).is_none());
}

#[test]
fn test_gate_refuses_a_dividend_nothing_bounded_above() {
    // `range` proving only the sign leaves the upper bound at the type's own
    // maximum, which lies past the window of a 64-bit dividend.
    let ty = HirType::I64;
    let unbounded = Interval::range(0, i128::MAX);
    assert!(folded(PARK_MILLER_MODULUS, &ty, unbounded).is_none());
}

#[test]
fn test_gate_refuses_a_dividend_with_no_stamped_proof() {
    let ty = HirType::I64;
    let mut site = remainder(dividend_local(&ty), PARK_MILLER_MODULUS, &ty, None);
    run_fold(&mut site);
    assert!(is_remainder(&site));
}

#[test]
fn test_gate_refuses_a_divisor_that_is_not_one_less_than_a_power_of_two() {
    let ty = HirType::I64;
    for modulus in [100, 2_147_483_646, 2_147_483_648, 1, 2, 0, -1] {
        assert!(
            folded(modulus, &ty, WHOLE_NONNEG).is_none(),
            "M = {modulus}"
        );
    }
}

#[test]
fn test_gate_refuses_a_dividend_that_could_fault_or_is_large() {
    let ty = HirType::I64;
    let m = PARK_MILLER_MODULUS;
    let quotient = arith(ArithOp::Div, dividend_local(&ty), literal(3, &ty), &ty);
    let mut site = remainder(quotient, m, &ty, Some(Interval::range(0, 100)));
    run_fold(&mut site);
    assert!(
        is_remainder(&site),
        "a division can fault and is not copied"
    );

    let mut wide = dividend_local(&ty);
    for _ in 0..5 {
        wide = arith(ArithOp::Add, wide, dividend_local(&ty), &ty);
    }
    let mut site = remainder(wide, m, &ty, Some(Interval::range(0, 100)));
    run_fold(&mut site);
    assert!(
        is_remainder(&site),
        "a large dividend is not read four times"
    );
}

#[test]
fn test_fold_of_a_product_dividend_keeps_the_site_id_and_mints_fresh_ones() {
    let ty = HirType::I64;
    let product = arith(
        ArithOp::Mul,
        dividend_local(&ty),
        literal(PARK_MILLER_MULTIPLIER, &ty),
        &ty,
    );
    let mut site = remainder(
        product,
        PARK_MILLER_MODULUS,
        &ty,
        Some(Interval::range(
            0,
            PARK_MILLER_MULTIPLIER * (PARK_MILLER_MODULUS - 1),
        )),
    );
    site.id = HirNodeId::new(SITE_NODE);
    run_fold(&mut site);
    assert!(!is_remainder(&site));
    assert_eq!(site.id, HirNodeId::new(SITE_NODE));
    for x in [0, 1, PARK_MILLER_MODULUS - 1, 123_456_789] {
        let value = x * PARK_MILLER_MULTIPLIER;
        assert_eq!(
            evaluate(&site, x, IntKind::I64),
            value % PARK_MILLER_MODULUS
        );
    }
}

/// A dividend read at one type and reduced into a result of another is not
/// the one-type shape the fold reads, so it keeps its remainder. The
/// same-type twin, identical in every other respect, is folded.
#[test]
fn test_gate_refuses_a_dividend_of_a_different_type_from_its_result() {
    let m = PARK_MILLER_MODULUS;
    let mut narrower = remainder(
        dividend_local(&HirType::I32),
        m,
        &HirType::I64,
        Some(Interval::range(0, 100)),
    );
    run_fold(&mut narrower);
    assert!(is_remainder(&narrower));

    let mut same_type = remainder(
        dividend_local(&HirType::I64),
        m,
        &HirType::I64,
        Some(Interval::range(0, 100)),
    );
    run_fold(&mut same_type);
    assert!(!is_remainder(&same_type));
}

// ── The decision journal ────────────────────────────────────────────

/// The id the remainder under test carries, so a line can be told to name it.
const SITE_NODE: u32 = 7;
/// A dividend interval inside the window of every divisor the tests use.
const SMALL_DIVIDEND: Interval = Interval::Range { lo: 0, hi: 100 };
/// `2^32 - 1`: a Mersenne literal whose shift is the width of a 32-bit type.
const FULL_WIDTH_MODULUS: i128 = 4_294_967_295;

/// Run the fold over `site` with a recorder live and hand back what was filed.
fn journalled(site: &mut HirExpr) -> Vec<Decision> {
    let recording = recorder().expect("a fresh thread is not recording");
    run_fold(site);
    recording.take()
}

/// The one line a considered remainder files.
fn the_line(mut log: Vec<Decision>) -> Decision {
    assert_eq!(log.len(), 1, "one remainder, one line: {log:?}");
    log.remove(0)
}

/// `dividend % modulus` in `ty`, named `SITE_NODE`.
fn named_remainder(
    dividend: HirExpr,
    modulus: i128,
    ty: &HirType,
    proven: Option<Interval>,
) -> HirExpr {
    let mut site = remainder(dividend, modulus, ty, proven);
    site.id = HirNodeId::new(SITE_NODE);
    site
}

fn declined(line: &Decision, blocker: Blocker) {
    assert_eq!(line.outcome, Outcome::Declined(blocker), "{line:?}");
    assert_eq!(line.subject, Subject::RemainderFold);
    assert_eq!(line.node, Some(HirNodeId::new(SITE_NODE)));
    assert_eq!(line.pass, "mersenne_modulo");
}

#[test]
fn test_journal_admitted_remainder_files_the_window_rule() {
    let ty = HirType::I64;
    let mut site = named_remainder(
        dividend_local(&ty),
        PARK_MILLER_MODULUS,
        &ty,
        Some(SMALL_DIVIDEND),
    );
    let line = the_line(journalled(&mut site));
    assert_eq!(
        line.outcome,
        Outcome::Applied(Reason::DividendInsideMersenneWindow)
    );
    assert_eq!(line.subject, Subject::RemainderFold);
    assert_eq!(line.node, Some(HirNodeId::new(SITE_NODE)));
    assert!(line.detail.contains("2147483647"), "{}", line.detail);
    assert!(!is_remainder(&site), "the fold was applied");
}

#[test]
fn test_journal_operand_types_that_differ_name_the_type_premise() {
    let mut site = named_remainder(
        dividend_local(&HirType::I32),
        PARK_MILLER_MODULUS,
        &HirType::I64,
        Some(SMALL_DIVIDEND),
    );
    declined(
        &the_line(journalled(&mut site)),
        Blocker::OperandTypesDiffer,
    );
}

#[test]
fn test_journal_divisor_that_is_not_a_literal_names_the_literal_premise() {
    let ty = HirType::I64;
    let mut site = arith(ArithOp::Mod, dividend_local(&ty), dividend_local(&ty), &ty);
    site.id = HirNodeId::new(SITE_NODE);
    declined(&the_line(journalled(&mut site)), Blocker::DivisorNotLiteral);
}

#[test]
fn test_journal_divisor_that_is_not_mersenne_names_the_literal() {
    let ty = HirType::I64;
    let mut site = named_remainder(dividend_local(&ty), 100, &ty, Some(SMALL_DIVIDEND));
    let line = the_line(journalled(&mut site));
    declined(&line, Blocker::DivisorNotMersenne);
    assert!(line.detail.contains("100"), "{}", line.detail);
}

#[test]
fn test_journal_divisor_below_the_smallest_shift_names_the_shift() {
    let ty = HirType::I64;
    let mut site = named_remainder(dividend_local(&ty), 1, &ty, Some(SMALL_DIVIDEND));
    let line = the_line(journalled(&mut site));
    declined(&line, Blocker::DivisorNotMersenne);
    assert!(line.detail.contains("smallest"), "{}", line.detail);
    let smallest = format!("2^{} - 1", super::divisor::MIN_MERSENNE_SHIFT);
    assert!(line.detail.contains(&smallest), "{}", line.detail);
}

#[test]
fn test_journal_divisor_shift_outside_the_width_names_the_width() {
    let ty = HirType::U32;
    let mut site = named_remainder(
        dividend_local(&ty),
        FULL_WIDTH_MODULUS,
        &ty,
        Some(SMALL_DIVIDEND),
    );
    let line = the_line(journalled(&mut site));
    declined(&line, Blocker::DivisorShiftOutsideWidth);
    assert!(line.detail.contains("32 bits"), "{}", line.detail);
}

#[test]
fn test_journal_dividend_without_a_proof_names_the_missing_range() {
    let ty = HirType::I64;
    let mut site = named_remainder(dividend_local(&ty), PARK_MILLER_MODULUS, &ty, None);
    declined(
        &the_line(journalled(&mut site)),
        Blocker::DividendRangeNotProven,
    );
}

#[test]
fn test_journal_dividend_that_may_be_negative_names_the_window_and_the_interval() {
    let ty = HirType::I64;
    let mut site = named_remainder(
        dividend_local(&ty),
        PARK_MILLER_MODULUS,
        &ty,
        Some(Interval::range(-1, 10)),
    );
    let line = the_line(journalled(&mut site));
    declined(&line, Blocker::DividendOutsideExactWindow);
    assert!(line.detail.contains("-1 to 10"), "{}", line.detail);
}

#[test]
fn test_journal_dividend_that_could_fault_names_the_operation() {
    let ty = HirType::I64;
    let quotient = arith(ArithOp::Div, dividend_local(&ty), literal(3, &ty), &ty);
    let mut site = named_remainder(quotient, PARK_MILLER_MODULUS, &ty, Some(SMALL_DIVIDEND));
    let line = the_line(journalled(&mut site));
    declined(&line, Blocker::DividendNotCheapToRepeat);
    assert!(line.detail.contains("division"), "{}", line.detail);
}

#[test]
fn test_journal_dividend_with_too_many_nodes_names_the_count() {
    let ty = HirType::I64;
    let mut wide = dividend_local(&ty);
    for _ in 0..5 {
        wide = arith(ArithOp::Add, wide, dividend_local(&ty), &ty);
    }
    let mut site = named_remainder(wide, PARK_MILLER_MODULUS, &ty, Some(SMALL_DIVIDEND));
    let line = the_line(journalled(&mut site));
    declined(&line, Blocker::DividendNotCheapToRepeat);
    assert!(line.detail.contains("11 nodes"), "{}", line.detail);
}

/// Only an integer `%` was ever a candidate: an addition files nothing.
#[test]
fn test_journal_expression_that_is_not_a_remainder_files_nothing() {
    let ty = HirType::I64;
    let mut sum = arith(ArithOp::Add, dividend_local(&ty), literal(1, &ty), &ty);
    assert!(journalled(&mut sum).is_empty());
}

/// The journal reads the verdict the rewrite is taken from: the same fixtures
/// fold, or keep their remainder, with a recorder open or not.
#[test]
fn test_journal_rewrite_is_unchanged_by_recording() {
    let ty = HirType::I64;
    let fixtures: [fn(&HirType) -> HirExpr; 3] = [
        |ty| {
            named_remainder(
                dividend_local(ty),
                PARK_MILLER_MODULUS,
                ty,
                Some(SMALL_DIVIDEND),
            )
        },
        |ty| named_remainder(dividend_local(ty), PARK_MILLER_MODULUS, ty, None),
        |ty| named_remainder(dividend_local(ty), 100, ty, Some(SMALL_DIVIDEND)),
    ];
    for fixture in fixtures {
        let mut quiet = fixture(&ty);
        run_fold(&mut quiet);
        let mut noisy = fixture(&ty);
        let _log = journalled(&mut noisy);
        assert_eq!(is_remainder(&quiet), is_remainder(&noisy));
        assert_eq!(quiet.id, noisy.id);
        if !is_remainder(&quiet) {
            for x in [0, 1, PARK_MILLER_MODULUS - 1, 100] {
                assert_eq!(
                    evaluate(&quiet, x, IntKind::I64),
                    evaluate(&noisy, x, IntKind::I64),
                    "x = {x}"
                );
            }
        }
    }
}
