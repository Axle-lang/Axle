//! Signed div/mod UB-guard elision analysis — stamp every `ArithBinary` `Div` /
//! `Mod` node whose divisor is provably `>= 1` with
//! `DivGuard::ProvenPositiveDivisor`.
//!
//! A positive divisor makes BOTH failing shapes of the signed guard
//! impossible at once: `divisor == 0` (the divide-by-zero trap) and
//! `divisor == -1 && dividend == INT_MIN` (the `sdiv` overflow trap).
//! So when the divisor is proven `>= 1` the whole guard is dead and
//! codegen (`ops::arith`) drops it — the `idiv`'s panic edge does not sit on
//! the loop's critical path, unblocking LLVM loop scheduling.
//!
//! # Proof rule (sound, intentionally narrow)
//!
//! The divisor of a signed `Div` / `Mod` is accepted as `>= 1` in two shapes,
//! both of which state their value in the program and so hold wherever a
//! later transform moves the division:
//!
//! - a **positive integer literal**;
//! - a read of a **bounded slot** whose declared window has a floor of `>= 1`
//!   ([`BoundedSlots`]), a local or parameter the body never writes and never
//!   takes the address of.
//!
//! A *variable* divisor proven `>= 1` by arithmetic reasoning is NOT accepted
//! **by this stamp**. Axle integers wrap in two's complement, so a "monotone"
//! local (`let d = 1; d += C`) can wrap past `INT_MAX` back to `0` / `-1`, at
//! which point the elided guard would have been the only thing standing between
//! the program and a `SIGFPE` / an `INT_MIN / -1` overflow. A flow fact is also
//! true only at the position it was computed at, and `licm` moves a divisor's
//! `let` into the preheader of a loop that may never run.
//!
//! That case is recovered soundly by [`super::positive_range`], which reads the
//! divisor's two's-complement-aware interval out of `range`'s
//! [`HirProgram::nonneg_values`] after every motion has run, and raises the same
//! `ProvenPositiveDivisor` half when the interval excludes both `0` and `-1`.
//!
//! # Ordering
//!
//! A transform row, directly before `licm`, which `requires` it along with `cse`
//! and `auto_vectorize`: `HirArithBinary::division_cannot_trap` reads the stamp,
//! and a division the stamp proves cannot trap is the one those rows may hoist,
//! share or widen. [`super::positive_range`] runs in the analyses phase, after
//! every transform, and folds its verdict into what this stamp wrote rather than
//! assigning over it, so the two proofs coexist on one node.
//!
//! # Vector divisors
//!
//! An integer vector division guards every lane, so the same proof is asked of
//! each lane: the divisor is a `splat` or a literal-list constructor whose lanes
//! are all integer literals in `1..=lane_max`. One literal at `0`, at a
//! negative value, or past the lane type's range leaves the whole division
//! guarded, because the guard is one branch over all lanes. Float lanes carry no
//! guard and are not stamped. A compound `v /= splat(4)` has no node to carry
//! the stamp and keeps its guard.
//!
//! Absence of proof keeps the guard: an un-run pass leaves the set empty
//! and every guard is emitted, which is correct (just unoptimised).
//!
//! Note a literal divisor is usually strength-reduced to a magic multiply by
//! `codegen::ops::const_div` (no guard at all), so the literal half is the
//! belt-and-braces path for the residual literal `idiv` sites.

use std::collections::HashSet;

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::ops::ArithOp;
use axle_hir_core::stamp::Reason;
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::{VectorOp, VectorShape};
use axle_interval::Interval;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};
use axle_sema_facts::int::bounded_slots::BoundedSlots;

use crate::hir_analyses::div_facts;
use crate::hir_analyses::nonneg_facts::{interval_proves_positive, SRC_DECLARED_WINDOW};

/// The schedule label a journal line is filed under.
pub(crate) const PASS_NAME: &str = "div_guard";

/// Entry point — stamp each `Div` / `Mod` node's own `DivGuard`. Idempotent:
/// the node's plan is rebuilt from scratch each run, which is why the write is
/// an assignment ([`crate::hir_analyses::div_facts::stamp_proven_positive`]) and not a
/// refinement.
pub(crate) fn compute(program: &mut HirProgram) {
    let mut safe: HashSet<HirNodeId> = HashSet::new();

    for f in program.iter_user_functions() {
        let slots = BoundedSlots::of(f);
        let mut stamper = DivGuardStamper {
            safe: &mut safe,
            slots: &slots,
        };
        stamper.visit_block(&f.body);
    }
    div_facts::stamp_proven_positive(program, &safe);
}

/// A literal divisor as written: a scalar literal, a vector splat, or a vector
/// literal list naming its smallest and largest lane.
#[derive(Clone, Copy)]
enum LiteralDivisor {
    Scalar(i128),
    Splat(i128),
    Lanes { smallest: i128, largest: i128 },
}

impl LiteralDivisor {
    /// The literal, or its lane range, in the journal's words.
    fn words(self) -> String {
        match self {
            Self::Scalar(n) => format!("divisor literal {n}"),
            Self::Splat(n) => format!("divisor splat of {n}"),
            Self::Lanes { smallest, largest } => {
                format!("divisor lane literals in {smallest}..={largest}")
            }
        }
    }
}

/// Which vector constructor built a literal divisor.
#[derive(Clone, Copy)]
enum VectorLiteralShape {
    Splat,
    List,
}

/// What the divisor of one division is, as far as this pass can read it.
#[derive(Clone, Copy)]
enum Divisor {
    Positive(LiteralDivisor),
    NonPositive(LiteralDivisor),
    /// A lane literal the lane type cannot hold, so the lane's value is not
    /// the literal's.
    PastLaneRange {
        value: i128,
        lane_max: i128,
    },
    /// A read of a bounded slot whose window has a floor of `>= 1`.
    PositiveWindow(Interval),
    /// A read of a bounded slot whose window admits `0` or a negative value.
    UnprovenWindow(Interval),
    Computed,
}

impl Divisor {
    fn of(rhs: &HirExpr, slots: &BoundedSlots) -> Self {
        if let Some(n) = rhs.as_int_literal() {
            let literal = LiteralDivisor::Scalar(n);
            return match n >= 1 {
                true => Self::Positive(literal),
                false => Self::NonPositive(literal),
            };
        }

        match slots.read(rhs) {
            Some(window) if interval_proves_positive(window, SRC_DECLARED_WINDOW) => {
                Self::PositiveWindow(window)
            }
            Some(window) => Self::UnprovenWindow(window),
            None => Self::Computed,
        }
    }

    /// The divisor of a division whose result is `result_ty`; `None` when that
    /// type has no integer UB guard to elide (a float, or float lanes).
    fn of_division(rhs: &HirExpr, result_ty: &HirType, slots: &BoundedSlots) -> Option<Self> {
        match VectorShape::from_vec_type(result_ty) {
            Some(shape) => shape
                .elem
                .int_range()
                .map(|(_, lane_max)| Self::of_lanes(rhs, lane_max)),
            None if result_ty.is_integer() => Some(Self::of(rhs, slots)),
            None => None,
        }
    }

    /// A vector divisor built from literal lanes (`splat(c)` or `T(c0, …)`):
    /// positive when every lane is in `1..=lane_max`. A lane past `lane_max` is
    /// not the value it spells once narrowed, so it declines like a zero does.
    fn of_lanes(rhs: &HirExpr, lane_max: i128) -> Self {
        let HirExprKind::Call(call) = &rhs.kind else {
            return Self::Computed;
        };

        let shape = match &call.target {
            HirCallTarget::VectorBuiltin {
                op: VectorOp::Splat,
                ..
            } => VectorLiteralShape::Splat,
            HirCallTarget::VectorBuiltin {
                op: VectorOp::LiteralConstruct,
                ..
            } => VectorLiteralShape::List,
            _ => return Self::Computed,
        };

        let Some(lanes) = call
            .args
            .iter()
            .map(HirExpr::as_int_literal)
            .collect::<Option<Vec<_>>>()
        else {
            return Self::Computed;
        };

        let (Some(&smallest), Some(&largest)) = (lanes.iter().min(), lanes.iter().max()) else {
            return Self::Computed;
        };

        let literal = match shape {
            VectorLiteralShape::Splat => LiteralDivisor::Splat(smallest),
            VectorLiteralShape::List => LiteralDivisor::Lanes { smallest, largest },
        };
        match (smallest >= 1, largest <= lane_max) {
            (true, true) => Self::Positive(literal),
            (false, _) => Self::NonPositive(literal),
            (true, false) => Self::PastLaneRange {
                value: largest,
                lane_max,
            },
        }
    }

    /// Whether the divisor is proven `>= 1`, the one premise the guard needs.
    fn proves_positive(self) -> bool {
        match self {
            Self::Positive(_) | Self::PositiveWindow(_) => true,
            Self::NonPositive(_)
            | Self::PastLaneRange { .. }
            | Self::UnprovenWindow(_)
            | Self::Computed => false,
        }
    }

    /// File this pass's verdict for the division at `node`, on both paths: a
    /// declined division would otherwise leave nothing behind but the absence of
    /// its id from the proven set.
    fn record_for(self, node: HirNodeId) {
        let (outcome, detail) = match self {
            Self::Positive(literal) => (
                Outcome::Applied(Reason::ProvenPositiveDivisorRange),
                literal.words(),
            ),
            Self::NonPositive(literal) => (
                Outcome::Declined(Blocker::DivisorNotProvenPositive),
                literal.words(),
            ),
            Self::PastLaneRange { value, lane_max } => (
                Outcome::Declined(Blocker::DivisorNotProvenPositive),
                format!(
                    "divisor lane literal {value} is past the lane type's range of at most {lane_max}"
                ),
            ),
            Self::PositiveWindow(window) => (
                Outcome::Applied(Reason::ProvenPositiveDivisorRange),
                format!("divisor window {window:?}"),
            ),
            Self::UnprovenWindow(window) => (
                Outcome::Declined(Blocker::DivisorNotProvenPositive),
                format!("divisor window {window:?}"),
            ),
            Self::Computed => (
                Outcome::Declined(Blocker::DivisorNotLiteral),
                "divisor is neither a literal nor a bounded slot".to_string(),
            ),
        };
        record(move || Decision {
            pass: PASS_NAME,
            function: None,
            node: Some(node),
            subject: Subject::DivGuard,
            outcome,
            detail,
        });
    }
}

/// Stamp every signed `Div` / `Mod` node whose divisor is a positive integer
/// literal or a read of a bounded slot whose window floor is `>= 1`.
struct DivGuardStamper<'a> {
    safe: &'a mut HashSet<HirNodeId>,
    slots: &'a BoundedSlots,
}

impl HirVisit for DivGuardStamper<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::ArithBinary(a) = &expr.kind {
            // The UB guard only fires on integer `Div` / `Mod`, scalar or
            // lane-wise; `expr.ty` is the result type.
            let divisor = match a.op {
                ArithOp::Div | ArithOp::Mod => Divisor::of_division(&a.rhs, &expr.ty, self.slots),
                ArithOp::Add | ArithOp::Sub | ArithOp::Mul => None,
            };

            if let Some(divisor) = divisor {
                if divisor.proves_positive() {
                    self.safe.insert(expr.id);
                }
                divisor.record_for(expr.id);
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId};
    use axle_hir_core::ops::CompoundOp;
    use axle_hir_core::ty::{BoundedWindow, HirType, ScalarSignedness};
    use axle_hir_core::verdict::DivGuard;

    use axle_hir::expr::{
        HirArithBinary, HirAssignExpr, HirCallExpr, HirCallTarget, HirCompoundExpr, HirExpr,
        HirLValue,
    };
    use axle_hir::program::{HirFunction, HirLocal, HirParameter};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

    use axle_sema_decisions::recorder;

    use super::*;

    fn node(id: u32, ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), Span::dummy(), ty, kind)
    }

    fn int_lit(id: u32, n: i128) -> HirExpr {
        node(id, HirType::I64, HirExprKind::IntLiteral(n))
    }

    fn div_mod(id: u32, op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        arith_typed(id, op, HirType::I64, lhs, rhs)
    }

    /// An `ArithBinary` whose op and result type are both caller-chosen — the
    /// two conditions (`op` is `Div`/`Mod`, `expr.ty` is an integer) the stamp
    /// gates on besides the divisor literal.
    fn arith_typed(id: u32, op: ArithOp, ty: HirType, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(
            id,
            ty.clone(),
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: ty,
                signedness: ScalarSignedness::Signed,
                exactness: Default::default(),
            }),
        )
    }

    fn ret(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Return(Some(e)), Span::dummy())
    }

    /// `f(<arg>)` — a container the stamper must descend into to reach a
    /// nested `Div`/`Mod`.
    fn call_with_arg(id: u32, arg: HirExpr) -> HirExpr {
        node(
            id,
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![arg],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        )
    }

    fn var_decl(local: u32, init: Option<HirExpr>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local),
                name: "x".into(),
                ty: HirType::I64,
                init,
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        )
    }

    fn fn_with(stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            name: "f".into(),
            return_type: HirType::I64,
            body: HirBlock::new(stmts, Span::dummy()),
            span: Span::dummy(),
            ..Default::default()
        }
    }

    fn run(f: HirFunction) -> HashSet<HirNodeId> {
        proven_positive_nodes(&run_program(f))
    }

    /// Ids of `Div` / `Mod` nodes whose stamped plan is
    /// `DivGuard::ProvenPositiveDivisor` — the answer read off the node.
    fn proven_positive_nodes(p: &HirProgram) -> HashSet<HirNodeId> {
        div_guards(p)
            .into_iter()
            .filter(|(_, g)| *g == DivGuard::ProvenPositiveDivisor)
            .map(|(id, _)| id)
            .collect()
    }

    fn run_program(f: HirFunction) -> HirProgram {
        let mut p = HirProgram::new();
        p.push_function(f);
        compute(&mut p);
        p
    }

    /// Every `Div` / `Mod` node in the program, paired with the guard plan it
    /// carries — the node-side answer the table must agree with.
    fn div_guards(p: &HirProgram) -> Vec<(HirNodeId, axle_hir_core::verdict::DivGuard)> {
        struct DivGuardCollector {
            guards: Vec<(HirNodeId, axle_hir_core::verdict::DivGuard)>,
        }
        impl HirVisit for DivGuardCollector {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::ArithBinary(a) = &e.kind {
                    if matches!(a.op, ArithOp::Div | ArithOp::Mod) {
                        self.guards.push((e.id, *a.div_facts().guard));
                    }
                }
                walk_hir_expr(self, e);
            }
        }
        let mut collector = DivGuardCollector { guards: Vec::new() };
        for f in &p.functions {
            collector.visit_block(&f.body);
        }
        collector.guards
    }

    #[test]
    fn test_div_positive_literal_divisor_is_stamped() {
        let div = div_mod(10, ArithOp::Mod, int_lit(1, 100), int_lit(2, 7));
        let f = fn_with(vec![HirStmt::new(
            HirStmtKind::Return(Some(div)),
            Span::dummy(),
        )]);
        assert!(run(f).contains(&HirNodeId::new(10)));
    }

    #[test]
    fn test_div_zero_literal_divisor_is_not_stamped() {
        // A literal `0` divisor is not `>= 1`; the guard must survive.
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), int_lit(2, 0));
        let f = fn_with(vec![HirStmt::new(
            HirStmtKind::Return(Some(div)),
            Span::dummy(),
        )]);
        assert!(run(f).is_empty());
    }

    #[test]
    fn test_div_negative_literal_divisor_is_not_stamped() {
        // A literal `-1` divisor keeps the guard: `INT_MIN / -1` overflows.
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), int_lit(2, -1));
        let f = fn_with(vec![HirStmt::new(
            HirStmtKind::Return(Some(div)),
            Span::dummy(),
        )]);
        assert!(run(f).is_empty());
    }

    #[test]
    fn test_div_monotone_local_divisor_is_not_stamped() {
        // let d = 2; d += 3; return n % d;
        // A *variable* divisor is refused even though `d` looks monotone:
        // `d += C` wraps in two's complement, so `d >= 1` is not sound. The
        // guard survives.
        let decl = var_decl(0, Some(int_lit(1, 2)));
        let compound = node(
            20,
            HirType::Unit,
            HirExprKind::Compound(HirCompoundExpr {
                exactness: Default::default(),
                op: CompoundOp::Arith(ArithOp::Add),
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(int_lit(21, 3)),
            }),
        );
        let div = div_mod(
            10,
            ArithOp::Mod,
            int_lit(2, 100),
            node(3, HirType::I64, HirExprKind::Local(LocalId::new(0))),
        );
        let f = fn_with(vec![
            decl,
            HirStmt::new(HirStmtKind::Expression(compound), Span::dummy()),
            HirStmt::new(HirStmtKind::Return(Some(div)), Span::dummy()),
        ]);
        assert!(run(f).is_empty());
    }

    /// The exact frontier of the `>= 1` proof rule: `1` is the smallest
    /// divisor for which BOTH failing shapes (`d == 0`, `d == -1 &&
    /// n == INT_MIN`) are impossible, so it must stamp. A rule tightened to
    /// `> 1` would silently keep a dead guard on every `/ 1`.
    #[test]
    fn test_div_guard_divisor_literal_one_is_stamped() {
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), int_lit(2, 1));
        assert!(run(fn_with(vec![ret(div)])).contains(&HirNodeId::new(10)));
    }

    /// The `Div` half of the op gate — the existing positive-literal proof
    /// runs through `Mod`, so without this a `Div`-only regression would go
    /// unseen.
    #[test]
    fn test_div_guard_div_op_positive_literal_divisor_is_stamped() {
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), int_lit(2, 7));
        assert!(run(fn_with(vec![ret(div)])).contains(&HirNodeId::new(10)));
    }

    /// The zero frontier on the `Mod` side: `x % 0` traps exactly like
    /// `x / 0`, so the guard must survive there too.
    #[test]
    fn test_div_guard_mod_zero_literal_divisor_is_not_stamped() {
        let m = div_mod(10, ArithOp::Mod, int_lit(1, 100), int_lit(2, 0));
        assert!(run(fn_with(vec![ret(m)])).is_empty());
    }

    /// A negative divisor beyond `-1` still fails the `>= 1` rule. `-7`
    /// cannot itself overflow an `sdiv`, so this pins the rule to the stated
    /// `>= 1` proof rather than a narrower "not 0 and not -1" reading.
    #[test]
    fn test_div_guard_mod_negative_literal_divisor_is_not_stamped() {
        let m = div_mod(10, ArithOp::Mod, int_lit(1, 100), int_lit(2, -7));
        assert!(run(fn_with(vec![ret(m)])).is_empty());
    }

    /// A parameter divisor carries no compile-time value: it can be `0` or
    /// `-1` at any call, so the guard is the only thing standing between the
    /// program and a `SIGFPE`.
    #[test]
    fn test_div_guard_param_divisor_is_not_stamped() {
        let p = node(3, HirType::I64, HirExprKind::Param(ParamId::new(0)));
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), p);
        assert!(run(fn_with(vec![ret(div)])).is_empty());
    }

    /// A call-returned divisor is opaque — same reasoning as a parameter.
    #[test]
    fn test_div_guard_call_divisor_is_not_stamped() {
        let d = call_with_arg(3, int_lit(4, 2));
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), d);
        assert!(run(fn_with(vec![ret(div)])).is_empty());
    }

    /// `n / (4 + 3)` is a constant to a human but an `ArithBinary` to the
    /// stamp: `as_int_literal` sees no literal, so the proof rule declines.
    /// The rule accepts the literal SHAPE, not a folded value — pinning that
    /// keeps the pass from being credited with a folding it does not do.
    #[test]
    fn test_div_guard_unfolded_constant_divisor_is_not_stamped() {
        let folded = arith_typed(6, ArithOp::Add, HirType::I64, int_lit(7, 4), int_lit(8, 3));
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), folded);
        assert!(run(fn_with(vec![ret(div)])).is_empty());
    }

    /// The result-type gate in isolation: an integer-literal divisor on a
    /// **float** division. The signed integer UB guard never fires there, so
    /// stamping the node would put a float `Div` in a set codegen reads to
    /// elide an integer guard.
    #[test]
    fn test_div_guard_float_result_type_is_not_stamped() {
        let div = arith_typed(
            10,
            ArithOp::Div,
            HirType::F64,
            int_lit(1, 100),
            int_lit(2, 7),
        );
        assert!(run(fn_with(vec![ret(div)])).is_empty());
    }

    /// The op gate in isolation: `n + 7` has a positive integer literal on
    /// the right but carries no divisor at all.
    #[test]
    fn test_div_guard_add_with_positive_literal_rhs_is_not_stamped() {
        let add = arith_typed(
            10,
            ArithOp::Add,
            HirType::I64,
            int_lit(1, 100),
            int_lit(2, 7),
        );
        assert!(run(fn_with(vec![ret(add)])).is_empty());
    }

    /// Same, for `Sub` — the two remaining `ArithOp`s must both fall through.
    #[test]
    fn test_div_guard_sub_with_positive_literal_rhs_is_not_stamped() {
        let sub = arith_typed(
            10,
            ArithOp::Sub,
            HirType::I64,
            int_lit(1, 100),
            int_lit(2, 7),
        );
        assert!(run(fn_with(vec![ret(sub)])).is_empty());
    }

    /// The stamper is a visitor, so a `Div` buried in a call argument must be
    /// reached — a top-level-only scan would leave most real divisions
    /// unstamped while still passing every straight-line test.
    #[test]
    fn test_div_guard_div_nested_in_call_argument_is_stamped() {
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), int_lit(2, 4));
        let call = call_with_arg(20, div);
        assert!(run(fn_with(vec![ret(call)])).contains(&HirNodeId::new(10)));
    }

    /// Sibling discrimination: the qualifying node is stamped and the
    /// non-qualifying one is not, in the SAME walk. An over-broad stamp that
    /// marked every `Div` would pass each single-node test above.
    #[test]
    fn test_div_guard_stamps_only_the_qualifying_sibling() {
        let good = div_mod(10, ArithOp::Div, int_lit(1, 100), int_lit(2, 4));
        let bad = div_mod(11, ArithOp::Div, int_lit(3, 100), int_lit(4, 0));
        let f = fn_with(vec![
            HirStmt::new(HirStmtKind::Expression(good), Span::dummy()),
            ret(bad),
        ]);
        let safe = run(f);
        assert!(safe.contains(&HirNodeId::new(10)));
        assert!(!safe.contains(&HirNodeId::new(11)));
    }

    /// `compute` walks `iter_user_functions`, which skips body-less `extern "C"` declarations. A
    /// native function has no Axle-authored body to optimise; pinning the skip
    /// keeps a future switch to `functions` from stamping ids that live in a
    /// declaration-only shell.
    #[test]
    fn test_div_guard_native_function_body_is_not_stamped() {
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), int_lit(2, 4));
        let mut f = fn_with(vec![ret(div)]);
        f.is_native = true;
        assert!(run(f).is_empty());
    }

    /// A division the proof rule declines keeps the fully-guarded default,
    /// provenance included: an un-revisited plan must read as lowering's own,
    /// not as a proof `div_guard` never made.
    #[test]
    fn test_div_guard_unproven_divisor_keeps_the_conservative_default_stamp() {
        let p = node(3, HirType::I64, HirExprKind::Param(ParamId::new(0)));
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), p);
        let prog = run_program(fn_with(vec![ret(div)]));
        assert_eq!(
            div_guards(&prog),
            vec![(HirNodeId::new(10), DivGuard::Checked)]
        );
    }

    /// The rebuild is authoritative on the node too: a plan left over from an
    /// earlier shape must not survive a run whose set no longer names it, or
    /// codegen drops a guard on a division nothing currently proves.
    #[test]
    fn test_div_guard_rerun_resets_a_node_the_set_no_longer_names() {
        let div = div_mod(10, ArithOp::Div, int_lit(1, 100), int_lit(2, 4));
        let mut p = HirProgram::new();
        p.push_function(fn_with(vec![ret(div)]));
        compute(&mut p);
        assert_eq!(
            div_guards(&p),
            vec![(HirNodeId::new(10), DivGuard::ProvenPositiveDivisor)]
        );
        // Rewrite the divisor to a value the rule declines, then re-run.
        let HirStmtKind::Return(Some(e)) = &mut p.functions[0].body.stmts[0].kind else {
            unreachable!("the fixture body is one return statement");
        };
        let HirExprKind::ArithBinary(a) = &mut e.kind else {
            unreachable!("the fixture return value is an arithmetic binary");
        };
        *a.rhs = int_lit(2, 0);
        compute(&mut p);
        assert!(proven_positive_nodes(&p).is_empty());
        assert_eq!(
            div_guards(&p),
            vec![(HirNodeId::new(10), DivGuard::Checked)]
        );
    }

    /// The journal names the *missing premise*, on both paths: without it a
    /// declined division leaves nothing behind but the absence of its id from
    /// the safe set, and "why is this still guarded" has no answer but the
    /// pass's own source.
    #[test]
    fn test_run_records_why_a_division_was_declined() {
        use axle_sema_decisions::{recorder, Blocker, Outcome};

        // `x / 2` qualifies; `x / y` does not, and the two must be
        // distinguishable in the record, not just in the set.
        let f = fn_with(vec![
            ret(div_mod(1, ArithOp::Div, int_lit(2, 8), int_lit(3, 2))),
            ret(div_mod(4, ArithOp::Div, int_lit(5, 8), local_i64(6, 0))),
        ]);
        let r = recorder().expect("nothing else is recording");
        let _ = run(f);
        let log = r.take();

        let applied: Vec<_> = log.iter().filter(|d| d.outcome.applied()).collect();
        assert_eq!(applied.len(), 1, "one literal divisor qualifies: {log:?}");
        assert_eq!(applied[0].node, Some(HirNodeId(1)));

        let declined: Vec<_> = log.iter().filter(|d| !d.outcome.applied()).collect();
        assert_eq!(
            declined.len(),
            1,
            "one non-literal divisor is refused: {log:?}"
        );
        assert_eq!(declined[0].node, Some(HirNodeId(4)));
        assert_eq!(
            declined[0].outcome,
            Outcome::Declined(Blocker::DivisorNotLiteral),
            "the refusal must name the premise that was missing, not the symptom"
        );
    }

    /// A local operand, for the non-literal divisor above.
    fn local_i64(id: u32, slot: u32) -> HirExpr {
        node(id, HirType::I64, HirExprKind::Local(LocalId::new(slot)))
    }

    /// `compute` walks every user function. A positive-literal division in a
    /// later function is stamped while the zero-divisor division before it is not,
    /// so a stamper that reads only the first body fails here.
    #[test]
    fn test_div_guard_positive_division_in_a_second_function_is_stamped() {
        let mut p = HirProgram::new();
        p.push_function(fn_with(vec![ret(div_mod(
            1,
            ArithOp::Div,
            int_lit(2, 100),
            int_lit(3, 0),
        ))]));
        p.push_function(fn_with(vec![ret(div_mod(
            4,
            ArithOp::Div,
            int_lit(5, 100),
            int_lit(6, 4),
        ))]));
        compute(&mut p);
        let safe = proven_positive_nodes(&p);
        assert!(safe.contains(&HirNodeId::new(4)));
        assert!(!safe.contains(&HirNodeId::new(1)));
    }

    /// The stamper descends the dividend: an inner division by a positive literal
    /// is stamped while the outer division by zero keeps its guard.
    #[test]
    fn test_div_guard_inner_division_in_the_dividend_is_stamped_outer_zero_divisor_kept() {
        let inner = div_mod(11, ArithOp::Div, int_lit(12, 100), int_lit(13, 2));
        let outer = div_mod(10, ArithOp::Div, inner, int_lit(14, 0));
        let safe = run(fn_with(vec![ret(outer)]));
        assert!(safe.contains(&HirNodeId::new(11)));
        assert!(!safe.contains(&HirNodeId::new(10)));
    }

    /// A divisor that is itself a `Mod` is not a literal, so the outer division
    /// keeps its guard, even though the inner `Mod` by `3` is stamped and its
    /// result can never be zero.
    #[test]
    fn test_div_guard_divisor_that_is_a_mod_by_a_literal_keeps_the_outer_guard() {
        let modulo = div_mod(11, ArithOp::Mod, local_i64(12, 0), int_lit(13, 3));
        let outer = div_mod(10, ArithOp::Div, int_lit(14, 100), modulo);
        let safe = run(fn_with(vec![ret(outer)]));
        assert!(safe.contains(&HirNodeId::new(11)));
        assert!(!safe.contains(&HirNodeId::new(10)));
    }

    /// A literal divisor that is present but not `>= 1` is declined with the
    /// blocker that names the missing premise. The generic "not a literal"
    /// blocker would hide that the literal was seen and refused.
    #[test]
    fn test_run_records_a_non_positive_literal_divisor_as_not_proven_positive() {
        use axle_sema_decisions::{recorder, Blocker, Outcome};

        let f = fn_with(vec![ret(div_mod(
            1,
            ArithOp::Div,
            int_lit(2, 100),
            int_lit(3, -5),
        ))]);
        let r = recorder().expect("nothing else is recording");
        let _ = run(f);
        let log = r.take();

        let decided: Vec<_> = log
            .iter()
            .filter(|d| d.node == Some(HirNodeId::new(1)))
            .collect();
        assert_eq!(decided.len(), 1, "one division, one verdict: {log:?}");
        assert_eq!(
            decided[0].outcome,
            Outcome::Declined(Blocker::DivisorNotProvenPositive)
        );
    }

    const SLOT: u32 = 0;
    const DIVISION: u32 = 10;

    fn window(lo: i128, hi: i128) -> HirType {
        HirType::bounded(HirType::I64, BoundedWindow { lo, hi })
    }

    /// `100 / <slot read>` returned, in a function whose slot 0 is a local of
    /// type `ty` and whose body also runs `extra` first.
    fn divide_by_local(ty: HirType, extra: Vec<HirStmt>) -> HirFunction {
        let div = div_mod(DIVISION, ArithOp::Div, int_lit(1, 100), local_i64(3, SLOT));
        let mut stmts = extra;
        stmts.push(ret(div));
        HirFunction {
            locals: vec![HirLocal {
                id: LocalId::new(SLOT),
                name: "d".into(),
                ty,
                ..Default::default()
            }],
            ..fn_with(stmts)
        }
    }

    fn divide_by_param(ty: HirType) -> HirFunction {
        let p = node(3, HirType::I64, HirExprKind::Param(ParamId::new(SLOT)));
        let div = div_mod(DIVISION, ArithOp::Div, int_lit(1, 100), p);
        HirFunction {
            params: vec![HirParameter {
                id: ParamId::new(SLOT),
                name: "d".into(),
                ty,
                ..Default::default()
            }],
            ..fn_with(vec![ret(div)])
        }
    }

    fn proven(f: HirFunction) -> bool {
        run(f).contains(&HirNodeId::new(DIVISION))
    }

    fn reassign_local() -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(node(
                21,
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(SLOT)),
                    value: Box::new(int_lit(22, 3)),
                }),
            )),
            Span::dummy(),
        )
    }

    fn take_address_of_local() -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(node(
                23,
                HirType::I64,
                HirExprKind::AddrOf(Box::new(local_i64(24, SLOT))),
            )),
            Span::dummy(),
        )
    }

    #[test]
    fn test_div_guard_bounded_local_with_a_floor_of_one_is_stamped() {
        assert!(proven(divide_by_local(window(1, 8), Vec::new())));
    }

    #[test]
    fn test_div_guard_bounded_param_with_a_floor_of_one_is_stamped() {
        assert!(proven(divide_by_param(window(1, 8))));
    }

    #[test]
    fn test_div_guard_bounded_local_mod_is_stamped_like_div() {
        let m = div_mod(DIVISION, ArithOp::Mod, int_lit(1, 100), local_i64(3, SLOT));
        let f = HirFunction {
            locals: divide_by_local(window(1, 8), Vec::new()).locals,
            ..fn_with(vec![ret(m)])
        };
        assert!(proven(f));
    }

    /// A window that contains `0` leaves the zero trap reachable.
    #[test]
    fn test_div_guard_window_containing_zero_is_not_stamped() {
        assert!(!proven(divide_by_local(window(0, 8), Vec::new())));
        assert!(!proven(divide_by_param(window(0, 8))));
    }

    /// A floor below zero admits `0` and `-1`: both trap inputs.
    #[test]
    fn test_div_guard_negative_window_is_not_stamped() {
        assert!(!proven(divide_by_local(window(-3, 8), Vec::new())));
    }

    /// A window that is entirely negative excludes zero and still admits `-1`.
    #[test]
    fn test_div_guard_all_negative_window_is_not_stamped() {
        assert!(!proven(divide_by_local(window(-8, -1), Vec::new())));
    }

    /// The tightest window the rule accepts and the widest it must not.
    #[test]
    fn test_div_guard_window_frontier_is_exactly_a_floor_of_one() {
        assert!(proven(divide_by_local(window(1, 1), Vec::new())));
        assert!(!proven(divide_by_local(window(0, 0), Vec::new())));
    }

    /// A reassigned slot is not a premise: the store check holds the window, but
    /// the write set cannot tell a store from an address, so it refuses both.
    #[test]
    fn test_div_guard_reassigned_bounded_local_is_not_stamped() {
        assert!(!proven(divide_by_local(
            window(1, 8),
            vec![reassign_local()]
        )));
    }

    /// An address skips the store check, so the slot may hold any value.
    #[test]
    fn test_div_guard_address_taken_bounded_local_is_not_stamped() {
        assert!(!proven(divide_by_local(
            window(1, 8),
            vec![take_address_of_local()]
        )));
    }

    #[test]
    fn test_div_guard_inverted_window_is_not_stamped() {
        assert!(!proven(divide_by_local(window(8, 1), Vec::new())));
    }

    /// The control: an unbounded integer slot proves nothing, whatever it holds.
    #[test]
    fn test_div_guard_unbounded_local_is_not_stamped() {
        assert!(!proven(divide_by_local(HirType::I64, Vec::new())));
    }

    /// A slot with no entry in the function's tables states no premise: the id
    /// space has holes and a read of an unknown id must not borrow another's.
    #[test]
    fn test_div_guard_read_of_an_undeclared_slot_is_not_stamped() {
        let div = div_mod(DIVISION, ArithOp::Div, int_lit(1, 100), local_i64(3, 7));
        let f = HirFunction {
            locals: divide_by_local(window(1, 8), Vec::new()).locals,
            ..fn_with(vec![ret(div)])
        };
        assert!(!proven(f));
    }

    /// The window case is journalled on both paths, with the missing premise
    /// named when it declines.
    #[test]
    fn test_run_records_a_window_divisor_on_both_paths() {
        use axle_sema_decisions::{recorder, Blocker, Decision, Outcome};

        /// The verdicts one run files. The recorder is held for the run alone,
        /// so a second call finds it free.
        fn journal_of(f: HirFunction) -> Vec<Decision> {
            let r = recorder().expect("nothing else is recording");
            let _ = run(f);
            r.take()
        }

        let applied = journal_of(divide_by_local(window(1, 8), Vec::new()));
        assert_eq!(applied.len(), 1, "{applied:?}");
        assert!(applied[0].outcome.applied());

        let declined = journal_of(divide_by_local(window(0, 8), Vec::new()));
        assert_eq!(declined.len(), 1, "{declined:?}");
        assert_eq!(
            declined[0].outcome,
            Outcome::Declined(Blocker::DivisorNotProvenPositive)
        );
    }

    /// A positive-literal divisor is recorded as applied on the division's own node,
    /// so the journal answers "why is this unguarded" with the proof.
    #[test]
    fn test_run_records_a_positive_literal_divisor_as_applied_on_its_node() {
        use axle_sema_decisions::recorder;

        let f = fn_with(vec![ret(div_mod(
            1,
            ArithOp::Div,
            int_lit(2, 100),
            int_lit(3, 4),
        ))]);
        let r = recorder().expect("nothing else is recording");
        let _ = run(f);
        let log = r.take();

        let decided: Vec<_> = log
            .iter()
            .filter(|d| d.node == Some(HirNodeId::new(1)))
            .collect();
        assert_eq!(decided.len(), 1, "one division, one verdict: {log:?}");
        assert!(decided[0].outcome.applied());
    }

    /// The journal names the literal shape: a scalar literal, a vector splat,
    /// and a lane value past the lane type's range read differently.
    #[test]
    fn test_journal_distinguishes_literal_splat_and_lane_range_divisors() {
        let detail_of = |f: HirFunction| -> String {
            let r = recorder().expect("nothing else is recording");
            let _ = run(f);
            let log = r.take();
            assert_eq!(log.len(), 1, "{log:?}");
            log[0].detail.clone()
        };

        let scalar = detail_of(fn_with(vec![ret(div_mod(
            1,
            ArithOp::Div,
            int_lit(2, 100),
            int_lit(3, 4),
        ))]));
        assert_eq!(scalar, "divisor literal 4");

        let shape = lanes_of(axle_hir_core::vector::VectorElem::U8);
        let splat = detail_of(fn_with(vec![ret(vector_div(
            shape,
            lane_builder(shape, VectorOp::Splat, vec![int_lit(51, 3)]),
        ))]));
        assert_eq!(splat, "divisor splat of 3");

        let past = detail_of(fn_with(vec![ret(vector_div(
            shape,
            lane_builder(shape, VectorOp::Splat, vec![int_lit(52, 256)]),
        ))]));
        assert!(
            past.contains("lane literal 256") && past.contains("255"),
            "got {past}"
        );
    }

    /// The node id of the vector division the fixtures below build.
    const VECTOR_DIVISION: HirNodeId = HirNodeId(10);

    fn lanes_of(elem: axle_hir_core::vector::VectorElem) -> VectorShape {
        const LANES: u32 = 8;
        VectorShape::new(elem, LANES)
    }

    /// `shape.splat(args…)` or `shape(args…)`, as the front end builds them.
    fn lane_builder(shape: VectorShape, op: VectorOp, args: Vec<HirExpr>) -> HirExpr {
        node(
            50,
            shape.vec(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin { shape, op },
                args,
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        )
    }

    fn splat_of(shape: VectorShape, lane: HirExpr) -> HirExpr {
        lane_builder(shape, VectorOp::Splat, vec![lane])
    }

    /// `local / divisor` over `shape`.
    fn vector_div(shape: VectorShape, divisor: HirExpr) -> HirExpr {
        let dividend = node(1, shape.vec(), HirExprKind::Local(LocalId::new(0)));
        arith_typed(
            VECTOR_DIVISION.0,
            ArithOp::Div,
            shape.vec(),
            dividend,
            divisor,
        )
    }

    fn vector_division_is_stamped(shape: VectorShape, divisor: HirExpr) -> bool {
        let div = vector_div(shape, divisor);
        run(fn_with(vec![ret(div)])).contains(&VECTOR_DIVISION)
    }

    #[test]
    fn test_div_guard_vector_division_by_a_positive_splat_is_stamped() {
        let shape = lanes_of(axle_hir_core::vector::VectorElem::I32);
        assert!(vector_division_is_stamped(
            shape,
            splat_of(shape, int_lit(51, 3))
        ));
    }

    #[test]
    fn test_div_guard_vector_division_by_positive_literal_lanes_is_stamped() {
        let shape = lanes_of(axle_hir_core::vector::VectorElem::U32);
        let lanes = (1..=8).map(|n| int_lit(60 + n as u32, n)).collect();
        let divisor = lane_builder(shape, VectorOp::LiteralConstruct, lanes);
        assert!(vector_division_is_stamped(shape, divisor));
    }

    /// One zero lane is enough: the guard is one branch over every lane.
    #[test]
    fn test_div_guard_vector_division_with_one_zero_lane_is_not_stamped() {
        let shape = lanes_of(axle_hir_core::vector::VectorElem::I32);
        let lanes = (0..8).map(|n| int_lit(60 + n as u32, n)).collect();
        let divisor = lane_builder(shape, VectorOp::LiteralConstruct, lanes);
        assert!(!vector_division_is_stamped(shape, divisor));
    }

    #[test]
    fn test_div_guard_vector_division_by_a_zero_splat_is_not_stamped() {
        let shape = lanes_of(axle_hir_core::vector::VectorElem::I32);
        assert!(!vector_division_is_stamped(
            shape,
            splat_of(shape, int_lit(51, 0))
        ));
    }

    /// `-1` is the lane the signed overflow guard exists for.
    #[test]
    fn test_div_guard_vector_division_by_a_minus_one_splat_is_not_stamped() {
        let shape = lanes_of(axle_hir_core::vector::VectorElem::I32);
        assert!(!vector_division_is_stamped(
            shape,
            splat_of(shape, int_lit(51, -1))
        ));
    }

    #[test]
    fn test_div_guard_vector_division_by_a_splat_of_a_variable_is_not_stamped() {
        let shape = lanes_of(axle_hir_core::vector::VectorElem::I32);
        let lane = node(51, HirType::I32, HirExprKind::Local(LocalId::new(2)));
        assert!(!vector_division_is_stamped(shape, splat_of(shape, lane)));
    }

    /// A literal past the lane type's range is not the value it spells.
    #[test]
    fn test_div_guard_vector_division_by_a_lane_literal_past_the_lane_type_is_not_stamped() {
        let shape = lanes_of(axle_hir_core::vector::VectorElem::U8);
        assert!(!vector_division_is_stamped(
            shape,
            splat_of(shape, int_lit(51, 256))
        ));
    }

    /// Float lanes carry no guard, so there is nothing for a stamp to elide.
    #[test]
    fn test_div_guard_float_vector_division_is_not_stamped() {
        let shape = lanes_of(axle_hir_core::vector::VectorElem::F32);
        let lane = node(51, HirType::F32, HirExprKind::FloatLiteral(4.0));
        assert!(!vector_division_is_stamped(shape, splat_of(shape, lane)));
    }

    /// The plan of every division over a vector type in the user's functions, in
    /// source order, after the whole schedule ran on `source`.
    fn vector_division_plans(source: &str) -> Vec<DivGuard> {
        struct Collector {
            plans: Vec<DivGuard>,
        }
        impl HirVisit for Collector {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::ArithBinary(a) = &e.kind {
                    let divides = matches!(a.op, ArithOp::Div | ArithOp::Mod);
                    if divides && VectorShape::from_vec_type(&e.ty).is_some() {
                        self.plans.push(*a.div_facts().guard);
                    }
                }
                walk_hir_expr(self, e);
            }
        }
        let program = crate::tests::analyze_code(source).expect("the fixture must analyse");
        let mut collector = Collector { plans: Vec::new() };
        for f in program.iter_user_functions() {
            collector.visit_block(&f.body);
        }
        collector.plans
    }

    /// The same shapes through the real front end: a literal `splat` divisor is
    /// proven, a `splat` of a parameter is not.
    #[test]
    fn test_div_guard_front_end_vector_division_by_a_literal_splat_is_proven() {
        let source = "\
            fn by_literal(v : i32x8) : i32x8 {\n\
                return v / i32x8::splat(3);\n\
            }\n\
            fn by_variable(v : i32x8, d : i32) : i32x8 {\n\
                return v / i32x8::splat(d);\n\
            }\n\
            fn main() : i32 {\n\
                return 0;\n\
            }\n";
        assert_eq!(
            vector_division_plans(source),
            vec![DivGuard::ProvenPositiveDivisor, DivGuard::Checked]
        );
    }
}
