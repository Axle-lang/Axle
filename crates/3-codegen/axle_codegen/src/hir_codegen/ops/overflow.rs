//! Integer overflow semantics: one instruction per `(meaning, fit)` pair of an
//! integer `+ - *`, `neg`, compound `+= -= *=` and `++ --`.
//!
//! # Pipeline role
//!
//! Entry: the two lowered operands of an operation and the
//! [`axle_hir::OverflowSafety`] the node carries — the meaning lowering wrote
//! from the source, the verdict the range engine stamped. Exit: the value the
//! meaning calls for. Nothing here decides whether the result fits; it reads the
//! stamp and transcribes it.
//!
//! ```text
//!   Exact      + Proven    add nsw / nuw          no check
//!   Exact      + Unproven  add / sub / mul        modulo 2^bits  (PLAIN_OPERATOR = Wraps)
//!                          llvm.*.with.overflow   trap on the overflow bit  (= Traps)
//!   Wrapping                add / sub / mul        modulo 2^bits
//!   Saturating              llvm.*.sat / clamp     the type's nearest bound
//!   Reported                llvm.*.with.overflow   `T | null`, null on the bit
//! ```
//!
//! The flag of a proven operation follows the node's signedness, because a flag
//! the proof does not back turns an overflow into `poison`: a signed type is
//! proven against `nsw`, an unsigned one against `nuw`. A signed sum the engine
//! proved in the unsigned window too ([`axle_hir::ArithFit::ProvenBothWays`])
//! carries both. A proven product carries no flag, the kernel's flagged builder
//! covering only `+` and `-`.
//!
//! A lane-wise vector operation is not lowered here: it stays modular, because a
//! vector instruction cannot say which lane overflowed. The vectoriser only
//! builds one from an operation that wraps or is proven in range.

use axle_common::IntKind;
use axle_hir::{ArithFit, ArithOp, ArithOverflow, OverflowSafety, PlainOverflow, ScalarSignedness};

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::compare::{IntCmp, OrderRel};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Cond, Int};
use axle_codegen_llvm_kernel::module;
use axle_codegen_llvm_kernel::widths::{FlaggedOp, IntWrapFlags};

use super::guard_msg::{self, OverflowingOperation};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::runtime_call::{emit_runtime_guard, GuardLabels};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// The operations whose result may leave the width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) enum CheckedOp {
    Add,
    Sub,
    Mul,
    /// `-x`, lowered as `0 - x` over the operand: the caller passes the zero.
    Neg,
}

impl CheckedOp {
    /// The checked form of a binary operator, `None` for `/` and `%`, whose
    /// failure modes are the division guards'.
    pub(in crate::hir_codegen) fn of(op: ArithOp) -> Option<Self> {
        match op {
            ArithOp::Add => Some(CheckedOp::Add),
            ArithOp::Sub => Some(CheckedOp::Sub),
            ArithOp::Mul => Some(CheckedOp::Mul),
            ArithOp::Div | ArithOp::Mod => None,
        }
    }

    fn flagged(self) -> Option<FlaggedOp> {
        match self {
            CheckedOp::Add => Some(FlaggedOp::Add),
            CheckedOp::Sub | CheckedOp::Neg => Some(FlaggedOp::Sub),
            CheckedOp::Mul => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            CheckedOp::Add => labels::LL_ADD,
            CheckedOp::Sub => labels::LL_SUB,
            CheckedOp::Mul => labels::LL_MUL,
            CheckedOp::Neg => labels::LL_NEG,
        }
    }

    fn operation(self) -> OverflowingOperation {
        match self {
            CheckedOp::Add => OverflowingOperation::Addition,
            CheckedOp::Sub => OverflowingOperation::Subtraction,
            CheckedOp::Mul => OverflowingOperation::Multiplication,
            CheckedOp::Neg => OverflowingOperation::Negation,
        }
    }

    fn overflow_stem(self, signedness: ScalarSignedness) -> &'static str {
        match (self, signedness.is_signed()) {
            (CheckedOp::Add, true) => labels::LL_INTR_SADD_OVERFLOW,
            (CheckedOp::Add, false) => labels::LL_INTR_UADD_OVERFLOW,
            (CheckedOp::Sub | CheckedOp::Neg, true) => labels::LL_INTR_SSUB_OVERFLOW,
            (CheckedOp::Sub | CheckedOp::Neg, false) => labels::LL_INTR_USUB_OVERFLOW,
            (CheckedOp::Mul, true) => labels::LL_INTR_SMUL_OVERFLOW,
            (CheckedOp::Mul, false) => labels::LL_INTR_UMUL_OVERFLOW,
        }
    }

    /// The clamping intrinsic of a sum or a difference; a product has none.
    fn saturating_stem(self, signedness: ScalarSignedness) -> Option<&'static str> {
        match (self, signedness.is_signed()) {
            (CheckedOp::Add, true) => Some(labels::LL_INTR_SADD_SAT),
            (CheckedOp::Add, false) => Some(labels::LL_INTR_UADD_SAT),
            (CheckedOp::Sub, true) => Some(labels::LL_INTR_SSUB_SAT),
            (CheckedOp::Sub, false) => Some(labels::LL_INTR_USUB_SAT),
            (CheckedOp::Mul | CheckedOp::Neg, _) => None,
        }
    }
}

/// One checked operation: what it is, what its source meant, and how its bits
/// read. Travels together through every emitter below.
#[derive(Debug, Clone, Copy)]
pub(in crate::hir_codegen) struct OverflowPlan {
    /// The operation.
    pub op: CheckedOp,
    /// The node's meaning and the engine's verdict.
    pub safety: OverflowSafety,
    /// Whether the operands are signed.
    pub signedness: ScalarSignedness,
}

/// The two operands of a checked operation.
#[derive(Clone, Copy)]
pub(in crate::hir_codegen) struct IntOperands<'ctx> {
    /// Left operand (the zero of a negation).
    pub lhs: Int<'ctx>,
    /// Right operand.
    pub rhs: Int<'ctx>,
}

/// Lowers an operation whose result is an integer: every meaning but
/// [`ArithOverflow::Reported`], which answers a `T | null` and goes through
/// [`lower_reported`].
pub(in crate::hir_codegen) fn lower_int<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    plan: OverflowPlan,
    operands: IntOperands<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    match plan.safety.meaning {
        ArithOverflow::Wrapping => modular(cg, plan.op, operands),
        ArithOverflow::Exact if plan.safety.is_proven_exact() => proven(cg, plan, operands),
        ArithOverflow::Exact => match ArithOverflow::PLAIN_OPERATOR {
            PlainOverflow::Wraps => modular(cg, plan.op, operands),
            PlainOverflow::Traps => trapping(cg, plan, operands),
        },
        ArithOverflow::Saturating => saturating(cg, plan, operands),
        ArithOverflow::Reported => Err(internal_err(msg::REPORTED_ARITH_LOWERS_AS_A_PAIR)),
    }
}

/// Lowers an operation that reports its overflow: the wrapped value, and the
/// flag that is `true` exactly when the exact result fitted the width.
pub(in crate::hir_codegen) fn lower_reported<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    plan: OverflowPlan,
    operands: IntOperands<'ctx>,
) -> Result<(Int<'ctx>, Cond<'ctx>), CodegenError> {
    if matches!(plan.op, CheckedOp::Neg) {
        return Err(internal_err(msg::REPORTED_ARITH_NEEDS_ADD_SUB_MUL));
    }
    let (value, overflowed) = with_overflow(cg, plan, operands)?;
    let fits = cg.ir().cond_not(overflowed, labels::LL_ARITH_FITS)?;
    Ok((value, fits))
}

/// The plain two's-complement instruction.
fn modular<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CheckedOp,
    operands: IntOperands<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let IntOperands { lhs, rhs } = operands;
    let label = op.label();
    Ok(match op {
        CheckedOp::Add => cg.ir().int_add(lhs, rhs, label)?,
        CheckedOp::Sub | CheckedOp::Neg => cg.ir().int_sub(lhs, rhs, label)?,
        CheckedOp::Mul => cg.ir().int_mul(lhs, rhs, label)?,
    })
}

/// A sum or difference the engine proved in range, carrying the flag its
/// signedness reads; a proven product is the plain one.
fn proven<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    plan: OverflowPlan,
    operands: IntOperands<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let Some(flagged) = plan.op.flagged() else {
        return modular(cg, plan.op, operands);
    };
    let flags = match (plan.signedness.is_signed(), plan.safety.fit.value) {
        (_, ArithFit::Unproven) => {
            return Err(internal_err(msg::PROVEN_ARITH_CARRIES_NO_PROOF));
        }
        (true, ArithFit::ProvenBothWays) => IntWrapFlags::NSW_NUW,
        (true, ArithFit::Proven) => IntWrapFlags::NSW,
        (false, ArithFit::Proven | ArithFit::ProvenBothWays) => IntWrapFlags::NUW,
    };
    Ok(cg
        .ir()
        .int_arith_flags(flagged, operands.lhs, operands.rhs, flags, plan.op.label())?)
}

/// An exact operation nothing proved in range: the overflow intrinsic, and an
/// abort on its bit.
fn trapping<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    plan: OverflowPlan,
    operands: IntOperands<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let (value, overflowed) = with_overflow(cg, plan, operands)?;
    let ty = integer_spelling(operands.lhs.bits(), plan.signedness);
    let message = guard_msg::integer_overflow(&ty, plan.op.operation());
    emit_runtime_guard(
        cg,
        overflowed,
        GuardLabels {
            panic: labels::LL_ARITH_OVF_PANIC,
            ok: labels::LL_ARITH_OVF_OK,
            abort: labels::LL_ARITH_OVF_ABORT,
        },
        &message,
    )?;
    Ok(value)
}

/// The operation through `llvm.*.with.overflow.iN`: the wrapped value and the
/// overflow bit.
fn with_overflow<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    plan: OverflowPlan,
    operands: IntOperands<'ctx>,
) -> Result<(Int<'ctx>, Cond<'ctx>), CodegenError> {
    let int_ty = operands.lhs.repr();
    let symbol =
        module::int_intrinsic_symbol(plan.op.overflow_stem(plan.signedness), int_ty.bits());
    let signature = cg.ir().overflow_intrinsic_type(int_ty);
    let intrinsic = cg.declare_shaped_fn(&symbol, signature)?;
    Ok(cg.ir().call_overflow_intrinsic(
        intrinsic,
        operands.lhs,
        operands.rhs,
        labels::LL_ARITH_OVF_CALL,
        labels::LL_ARITH_OVF_VALUE,
        labels::LL_ARITH_OVF_BIT,
    )?)
}

/// The operation clamped to the nearest bound of the type.
fn saturating<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    plan: OverflowPlan,
    operands: IntOperands<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    if matches!(plan.op, CheckedOp::Neg) {
        return Err(internal_err(msg::SATURATING_ARITH_NEEDS_ADD_SUB_MUL));
    }
    let Some(stem) = plan.op.saturating_stem(plan.signedness) else {
        return saturating_product(cg, plan, operands);
    };
    let IntOperands { lhs, rhs } = operands;
    let int_ty = lhs.repr();
    let symbol = module::int_intrinsic_symbol(stem, int_ty.bits());
    let args = CallArgs::new().and(lhs).and(rhs);
    let signature = args.fn_type(int_ty)?;
    let intrinsic = cg.declare_shaped_fn(&symbol, signature)?;
    let site = cg.ir().call(intrinsic, &args, labels::LL_ARITH_SAT_CALL)?;
    let value = cg.call_basic_value(site, msg::SATURATING_INTRINSIC_NO_VALUE)?;
    Ok(downcast::expect_int(
        value,
        "a saturating integer intrinsic returns an integer",
    )?)
}

/// A product clamped to the bound of its sign: the unsigned maximum, or for a
/// signed one the minimum when the operands' signs differ and the maximum when
/// they agree. LLVM has no saturating multiply, so the overflow intrinsic and a
/// select stand in.
fn saturating_product<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    plan: OverflowPlan,
    operands: IntOperands<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let (product, overflowed) = with_overflow(cg, plan, operands)?;
    let int_ty = operands.lhs.repr();
    let bound = match plan.signedness.is_signed() {
        false => int_ty.const_all_ones(),
        true => {
            let kind = IntKind::new(int_ty.bits(), true)
                .ok_or_else(|| internal_err(msg::INTEGER_WIDTH_HAS_NO_KIND))?;
            let lowest = cg.ir().const_exact(int_ty, kind.min())?;
            let highest = cg.ir().const_exact(int_ty, kind.max())?;
            let sign_bits =
                cg.ir()
                    .xor(operands.lhs, operands.rhs, labels::LL_ARITH_SAT_SIGN_BITS)?;
            let signs_differ = cg.ir().int_compare(
                IntCmp::signed(OrderRel::Lt),
                sign_bits,
                int_ty.const_zero(),
                labels::LL_ARITH_SAT_SIGNS_DIFFER,
            )?;
            cg.ir()
                .select(signs_differ, lowest, highest, labels::LL_ARITH_SAT_BOUND)?
        }
    };
    Ok(cg
        .ir()
        .select(overflowed, bound, product, labels::LL_ARITH_SAT_PRODUCT)?)
}

/// `i32`, `u8`: the source spelling of the integer type of `bits` and
/// `signedness`.
fn integer_spelling(bits: u32, signedness: ScalarSignedness) -> String {
    let prefix = match signedness.is_signed() {
        true => 'i',
        false => 'u',
    };
    format!("{prefix}{bits}")
}

/// A test states the instruction an unproven plain operation lowers to once, for
/// whichever policy the language holds: `intrinsic` when the plain operator
/// traps, `plain` (and no overflow intrinsic anywhere) when it wraps.
#[cfg(test)]
pub(in crate::hir_codegen) fn assert_unproven_plain(ir: &str, intrinsic: &str, plain: &str) {
    match ArithOverflow::PLAIN_OPERATOR {
        PlainOverflow::Traps => {
            assert!(
                ir.contains(intrinsic),
                "expected `{intrinsic}` — IR was:\n{ir}"
            )
        }
        PlainOverflow::Wraps => {
            assert!(ir.contains(plain), "expected `{plain}` — IR was:\n{ir}");
            assert!(
                !ir.contains("with.overflow"),
                "a wrapping plain operator carries no check — IR was:\n{ir}"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_integer_spelling_follows_the_signedness() {
        assert_eq!(integer_spelling(32, ScalarSignedness::Signed), "i32");
        assert_eq!(integer_spelling(8, ScalarSignedness::Unsigned), "u8");
    }

    #[test]
    fn test_checked_op_of_division_is_none() {
        assert_eq!(CheckedOp::of(ArithOp::Div), None);
        assert_eq!(CheckedOp::of(ArithOp::Mod), None);
        assert_eq!(CheckedOp::of(ArithOp::Mul), Some(CheckedOp::Mul));
    }
}
