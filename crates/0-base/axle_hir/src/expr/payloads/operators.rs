//! Operator and mutation payloads: binary and unary operators, assignment, compound assignment and increment.
//!
//! Each carries the signedness and exactness verdicts sema stamps for instruction selection.
//!
//! Entry: the payloads are built unstamped, every verdict at its conservative
//! default. Exit: sema's analyses have stamped them, and the trap predicates on
//! [`HirArithBinary`] (`can_trap_on_overflow`, `division_cannot_trap`) read only
//! those stamps, so a pass that moves an operation asks them and nothing else.

use axle_hir_core::ops::{ArithOp, BitOp, CmpOp, CompoundOp, IncDecOp, LogicOp, UnaryOp};
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::verdict::{
    ArithOverflow, DivFacts, OverflowSafety, PlainOverflow, RangeSignedness,
};

use crate::expr::call_target::HirLValue;
use crate::expr::{HirExpr, HirExprKind};

/// Eager arithmetic binary operator payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirArithBinary {
    pub op: ArithOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
    /// Unified type the two operands must be coerced to before the
    /// operation. Computed by sema (using
    /// [`HirType::promote_numeric`]) at lowering time;
    /// codegen reads the field instead of re-running the promotion
    /// rule. Defaults to `Unit` when sema couldn't promote — codegen
    /// then falls back to `lhs.ty`.
    pub unified_ty: HirType,
    /// Signedness witness for the integer `sdiv`/`udiv`, `srem`/`urem`
    /// selection, stamped by sema's `hir_analyses::scalar_signedness`
    /// from [`Self::unified_ty`] and read by codegen's `ops::arith`.
    /// Defaults to `Signed` (`#[serde(default)]` keeps pre-field
    /// `stdlib_meta.bin` blobs deserialisable), the witness every current
    /// scalar carries.
    #[serde(default)]
    pub signedness: ScalarSignedness,
    /// What must be emitted around an integer `Div` / `Mod`, and what the
    /// interval analysis proved about each operand — see [`axle_hir_core::verdict::DivFacts`].
    /// Inert for every other [`ArithOp`]. Absent means every guard kept; the
    /// storage and persistence reasons are on [`DivFacts`].
    #[serde(skip)]
    pub div: Option<Box<DivFacts>>,
    /// What the operation means when its result leaves the width, and whether
    /// that was proven impossible — see [`OverflowSafety`]. Named for the exact
    /// result the plain operator promises; what it does outside the width is
    /// [`ArithOverflow::PLAIN_OPERATOR`]'s decision.
    ///
    /// The meaning is persisted, the proof is not.
    pub exactness: OverflowSafety,
}

impl HirArithBinary {
    /// The division plan for this operation — the all-conservative default for
    /// an operation no pass stamped, which is every non-`Div`/`Mod` node.
    pub fn div_facts(&self) -> DivFacts {
        self.div.as_deref().copied().unwrap_or_default()
    }

    /// The division `expr` computes, when it is one: the node a [`DivGuard`] describes.
    ///
    /// [`DivGuard`]: axle_hir_core::verdict::DivGuard
    pub fn division_in(expr: &mut HirExpr) -> Option<&mut Self> {
        let HirExprKind::ArithBinary(operation) = &mut expr.kind else {
            return None;
        };
        operation.op.is_division().then_some(operation)
    }

    /// The division plan, allocating the conservative default on first write.
    /// The only way a pass stamps a division.
    pub fn div_mut(&mut self) -> &mut DivFacts {
        self.div.get_or_insert_with(Box::default)
    }

    /// Stamp [`Self::signedness`]. The last writer wins: the value is a pure
    /// function of [`Self::unified_ty`], and `hir_analyses::scalar_signedness`
    /// restates it after every transform has run.
    pub fn set_signedness(&mut self, signedness: ScalarSignedness) {
        self.signedness = signedness;
    }

    /// `true` when this integer operation can abort on overflow: an exact
    /// scalar `+ - *` that no analysis proved to stay inside its window, under
    /// a policy that traps on overflow (the language's own policy for the plain
    /// operator is [`ArithOverflow::PLAIN_OPERATOR`]). A float or lane-wise
    /// vector operation never does.
    ///
    /// The question a pass that moves, duplicates or reorders an operation asks
    /// beside [`Self::division_cannot_trap`], so it never hoists a trap ahead of
    /// a guard or into a loop that runs zero times.
    pub fn can_trap_on_overflow(&self) -> bool {
        self.can_trap_on_overflow_under(ArithOverflow::PLAIN_OPERATOR)
    }

    /// [`Self::can_trap_on_overflow`] under an explicit `policy` rather than the
    /// language's.
    pub fn can_trap_on_overflow_under(&self, policy: PlainOverflow) -> bool {
        // `/` and `%` carry the default `Exact` meaning but have no overflow
        // check of their own: their traps are the `DivFacts` guards.
        let has_overflow_check = match self.op {
            ArithOp::Add | ArithOp::Sub | ArithOp::Mul => true,
            ArithOp::Div | ArithOp::Mod => false,
        };
        has_overflow_check && self.unified_ty.is_integer() && self.exactness.can_trap_under(policy)
    }

    /// `true` when evaluating the operation modulo its width, lane by lane or
    /// as a shift, computes the same result: a float, or an integer operation
    /// that wraps or is proven never to leave its window.
    pub fn is_modular_safe(&self) -> bool {
        self.unified_ty.is_float() || self.exactness.permits_modular_rewrite()
    }

    /// `true` when this division or remainder cannot trap, whatever the
    /// dividend. The one answer to "can this division abort", shared with
    /// [`Self::can_trap`](crate::expr::HirArithBinary::can_trap).
    ///
    /// A float one never does: IEEE-754 answers a zero divisor with `±Inf` or
    /// `NaN`. An integer one traps on `0` and on `-1` (paired with `INT_MIN` the
    /// quotient overflows), so it is total in two cases: a literal divisor
    /// other than those two, or a stamped [`axle_hir_core::verdict::DivGuard`] that has dropped **both**
    /// guards — the divisor is proven `>= 1`, which excludes `0` and `-1` for
    /// every dividend. A guard that keeps either one (the default, or loop
    /// invariance alone) says nothing about the divisor's value, so it stays on
    /// the trapping side, which keeps a pass that moves or widens the division
    /// from hoisting a trap.
    pub fn division_cannot_trap(&self) -> bool {
        if self.unified_ty.is_float() {
            return true;
        }
        let guard = *self.div_facts().guard;
        if !guard.needs_zero_guard() && !guard.needs_overflow_guard() {
            return true;
        }
        match self.rhs.as_int_literal() {
            Some(divisor) => divisor != 0 && divisor != -1,
            None => false,
        }
    }
}

/// Comparison binary operator payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirCmpBinary {
    pub op: CmpOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
    /// Common operand type for the comparison. See
    /// [`HirArithBinary::unified_ty`].
    pub unified_ty: HirType,
    /// Signedness witness picking the `S*` vs `U*` integer order
    /// predicate. Stamped by sema from [`Self::unified_ty`], read by
    /// codegen's `ops::cmp`. See [`HirArithBinary::signedness`].
    #[serde(default)]
    pub signedness: ScalarSignedness,
}

impl HirCmpBinary {
    /// Whether the comparison reads the characters behind its operands, and not only the
    /// operands.
    pub fn compares_texts(&self) -> bool {
        self.unified_ty.peel_nullable().is_string()
    }

    /// Stamp [`Self::signedness`], under the rule of
    /// [`HirArithBinary::set_signedness`]. A transform that rebuilds a
    /// comparison states the answer for its own operand type, so the node stays
    /// true until the analysis restates it.
    pub fn set_signedness(&mut self, signedness: ScalarSignedness) {
        self.signedness = signedness;
    }

    /// The common type an identity comparison (`===`, `!==`) is stamped with:
    /// a raw address, so codegen compares the two operands as pointers, as it
    /// does for any two handles.
    pub fn identity_type() -> HirType {
        HirType::Ptr(None)
    }

    /// Whether the operands are compared as addresses, whatever their types:
    /// the stamp [`Self::identity_type`] leaves, and the one thing telling
    /// `===` from `==` on two objects.
    pub fn compares_addresses(&self) -> bool {
        matches!(self.unified_ty, HirType::Ptr(_))
    }
}

/// Short-circuit logical binary operator payload (`&&` / `||`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirLogicBinary {
    pub op: LogicOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
}

/// Bit-wise binary operator payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirBitBinary {
    pub op: BitOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
    /// Signedness of the shifted / masked value, stamped by sema's
    /// `hir_analyses::scalar_signedness` from the **left** operand's type and
    /// read by codegen's `ops::bit` to pick `ashr` vs `lshr` on `>>` and
    /// `sext` vs `zext` when reconciling the widths of `& | ^`.
    ///
    /// The left operand rather than a promoted join, because a shift does not
    /// promote: `u32 << i64_count` is a `u32`. For `& | ^` the two operands
    /// already agree — a disagreement is E0037 — so the left one answers for
    /// both.
    ///
    /// Without it `>>` picked its instruction from the *operator*: `Shr` meant
    /// `ashr` and `Ushr` meant `lshr`, so `u32(4000000000) >> 1` answered
    /// 4147483648. `#[serde(default)]` keeps a pre-field `stdlib_meta.bin`
    /// deserialisable, and `Signed` is what every such blob meant.
    #[serde(default)]
    pub signedness: ScalarSignedness,
}

impl HirBitBinary {
    /// Stamp [`Self::signedness`], under the rule of
    /// [`HirArithBinary::set_signedness`].
    pub fn set_signedness(&mut self, signedness: ScalarSignedness) {
        self.signedness = signedness;
    }
}

/// Range expression payload — `lo..hi` or `lo..=hi`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirRangeBinary {
    pub inclusive: bool,
    pub lo: Box<HirExpr>,
    pub hi: Box<HirExpr>,
    /// Signedness witness stamped by sema's
    /// `hir_analyses::index_signedness`. Codegen reads this to pick
    /// `ULE`/`ULT` (both ≥ 0) vs `SLE`/`SLT` (mixed). Default
    /// `MixedSigned` so a HIR constructed before the analysis ran
    /// produces correct (if pessimistic) IR. `#[serde(default)]` keeps
    /// pre-field `stdlib_meta.bin` blobs deserialisable, matching the sibling
    /// witnesses on [`HirArithBinary`] / [`HirCmpBinary`] / [`HirCastExpr`].
    #[serde(default)]
    pub signedness: RangeSignedness,
}

impl HirRangeBinary {
    /// Stamp [`Self::signedness`]; `hir_analyses::index_signedness` alone
    /// concludes it, and restates it on every run.
    pub fn set_signedness(&mut self, signedness: RangeSignedness) {
        self.signedness = signedness;
    }
}

/// Unary operator payload — `-x`, `!x`, `~x`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirUnaryExpr {
    pub op: UnaryOp,
    pub operand: Box<HirExpr>,
    /// What an integer `-x` means when `x` is the minimum of its width, and
    /// whether that was proven impossible — see [`HirArithBinary::exactness`].
    /// Inert for `!` and `~`, and for a float operand. The meaning is
    /// persisted, the proof is not.
    pub exactness: OverflowSafety,
}

/// Assignment payload — `target = value`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirAssignExpr {
    pub target: HirLValue,
    pub value: Box<HirExpr>,
}

/// Compound assignment payload — `target <op>= value`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirCompoundExpr {
    pub op: CompoundOp,
    pub target: HirLValue,
    pub value: Box<HirExpr>,
    /// What an integer `+= -= *=` means when the result leaves the slot's
    /// width, and whether that was proven impossible — see
    /// [`HirArithBinary::exactness`]. Inert for a bitwise, `/=` or `%=`
    /// compound and for a float or vector slot.
    pub exactness: OverflowSafety,
}

/// Increment / decrement payload — `x++`, `x--`, `++x`, `--x`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirIncDecExpr {
    pub target: HirLValue,
    pub op: IncDecOp,
    /// What `++` / `--` means at the limit of the slot's width, and whether
    /// that was proven impossible — see [`HirArithBinary::exactness`]. The step
    /// is the constant one, so the proof needs only the slot's own interval.
    pub exactness: OverflowSafety,
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::stamp::{PassId, Reason, Stamped};
    use axle_hir_core::verdict::DivGuard;

    use super::*;
    use crate::expr::HirExprKind;

    fn operand(ty: HirType, kind: HirExprKind) -> Box<HirExpr> {
        Box::new(HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind))
    }

    fn division(ty: HirType, divisor: HirExprKind) -> HirArithBinary {
        HirArithBinary {
            op: ArithOp::Div,
            lhs: operand(ty.clone(), HirExprKind::IntLiteral(7)),
            rhs: operand(ty.clone(), divisor),
            unified_ty: ty,
            signedness: Default::default(),
            div: None,
            exactness: Default::default(),
        }
    }

    /// The last writer wins, so a transform's provisional answer is replaced by
    /// the analysis that restates it.
    #[test]
    fn test_set_signedness_last_writer_wins_on_every_operator_payload() {
        let mut arith = division(HirType::I32, HirExprKind::IntLiteral(2));
        arith.set_signedness(ScalarSignedness::Unsigned);
        arith.set_signedness(ScalarSignedness::Signed);
        assert_eq!(arith.signedness, ScalarSignedness::Signed);

        let mut range = HirRangeBinary {
            inclusive: false,
            lo: operand(HirType::I32, HirExprKind::IntLiteral(0)),
            hi: operand(HirType::I32, HirExprKind::IntLiteral(8)),
            signedness: RangeSignedness::default(),
        };
        range.set_signedness(RangeSignedness::BothNonNeg);
        range.set_signedness(RangeSignedness::MixedSigned);
        assert_eq!(range.signedness, RangeSignedness::MixedSigned);
    }

    #[test]
    fn test_division_cannot_trap_float_runtime_divisor_is_total() {
        let divisor = HirExprKind::Local(axle_hir_core::ids::LocalId::new(0));
        assert!(division(HirType::F64, divisor).division_cannot_trap());
    }

    #[test]
    fn test_division_cannot_trap_integer_literal_zero_can_trap() {
        let divisor = HirExprKind::IntLiteral(0);
        assert!(!division(HirType::I32, divisor).division_cannot_trap());
    }

    #[test]
    fn test_division_cannot_trap_integer_literal_minus_one_can_trap() {
        let divisor = HirExprKind::IntLiteral(-1);
        assert!(!division(HirType::I32, divisor).division_cannot_trap());
    }

    #[test]
    fn test_division_cannot_trap_integer_literal_two_is_total() {
        let divisor = HirExprKind::IntLiteral(2);
        assert!(division(HirType::I32, divisor).division_cannot_trap());
    }

    #[test]
    fn test_division_cannot_trap_integer_runtime_divisor_can_trap() {
        let divisor = HirExprKind::Local(axle_hir_core::ids::LocalId::new(0));
        assert!(!division(HirType::I32, divisor).division_cannot_trap());
    }

    /// A runtime divisor under `guard`, stamped by the pass that owns the proof.
    fn runtime_division_guarded(guard: DivGuard) -> HirArithBinary {
        let mut op = division(
            HirType::I32,
            HirExprKind::Local(axle_hir_core::ids::LocalId::new(0)),
        );
        op.div_mut().set_guard(Stamped::new(
            guard,
            PassId::DivGuard,
            Reason::ProvenPositiveDivisorRange,
        ));
        op
    }

    #[test]
    fn test_division_cannot_trap_checked_guard_can_trap() {
        assert!(!runtime_division_guarded(DivGuard::Checked).division_cannot_trap());
    }

    #[test]
    fn test_division_cannot_trap_loop_invariance_alone_can_trap() {
        let op = runtime_division_guarded(DivGuard::MagicMultiplyInvariant);
        assert!(!op.division_cannot_trap());
    }

    #[test]
    fn test_division_cannot_trap_proven_positive_divisor_is_total() {
        let op = runtime_division_guarded(DivGuard::ProvenPositiveDivisor);
        assert!(op.division_cannot_trap());
    }

    #[test]
    fn test_division_cannot_trap_magic_multiply_proven_positive_is_total() {
        let op = runtime_division_guarded(DivGuard::MagicMultiplyProvenPositive);
        assert!(op.division_cannot_trap());
    }
}

#[cfg(test)]
#[path = "operators_tests.rs"]
mod operators_tests;
