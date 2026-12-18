//! Loop-invariant runtime-divisor `/` `%` strength reduction: replaces the
//! in-loop hardware `idiv` on a divisor sema proved loop-invariant (the node's
//! [`axle_hir_core::verdict::DivGuard`], read through
//! [`axle_hir_core::verdict::DivGuard::uses_magic_multiply`]) with a magic-multiply whose
//! `(M, shift, add)` come from the pure runtime helper `axle_sdiv_magic(d)`.
//! Being `memory(none)`, that call is lifted out of the loop by LLVM's LICM.
//! LLVM never strength-reduces a *runtime* divisor on its own, so this fills the
//! gap for the one shape where it pays: a divisor that does not change across
//! the loop.
//!
//! # Shape
//!
//! `axle_sdiv_magic` returns the magic constants only for `|d| ≥ 2`; for
//! `d ∈ {−1, 0, 1}` no magic exists (identity / negation / trap). So the site
//! is emitted as a divisor-value unswitch, a branch LLVM's loop-unswitching
//! hoists since `d` is loop-invariant:
//!
//! ```text
//!   if |d| ≥ 2  → magic-multiply (UB-guard-free: d ≠ 0 and d ≠ −1 here)
//!   else        → the ordinary guarded hardware idiv (handles 0 / ±1)
//! ```
//!
//! # A speed change, never a correctness one
//!
//! The magic path reproduces `sdiv`/`srem` bit-for-bit for every `i64` dividend
//! (tested in `axle_runtime::strength_reduce` and for `signed_magic_64` in
//! `axle_common::strength_reduce`), and the small-divisor arm is the ordinary
//! guarded lowering. If sema mis-stamped a divisor that in fact varies, the
//! magic prep fails to hoist (recomputed per iteration): slower, never wrong.
//! Gated by `OptLevel::wants_runtime_div_magic` to the levels that run LICM;
//! without it the prep would be a per-iteration division-bearing call.

use axle_common::abi::symbol;
use axle_common::strength_reduce::{
    SDIV_AUX_ADD_BIAS, SDIV_AUX_ADD_OFFSET_BITS, SDIV_AUX_FIELD_BITS,
};
use axle_common::IntBits;
use axle_hir_core::ops::ArithOp;
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_hir::expr::HirArithBinary;

use axle_codegen_llvm_kernel::calls::ShapedReturn;
use axle_codegen_llvm_kernel::compare::{IntCmp, OrderRel, Signedness};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::Int;
use axle_codegen_llvm_kernel::regions::{CondBranch, CondBranchLabels};
use axle_codegen_llvm_kernel::widths::SignFill;

use super::arith::{arith_int, ArithOperands};
use super::const_div::{magic_remainder, shift_and_signbit};
use super::div_guard::{self, DivGuardClauses, DivPlan};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::runtime::call_builder::RuntimeCall;
use crate::ProgramCodegen;

/// Mask selecting one packed `aux` field. The field width, its offset and the
/// bias are shared with the runtime through `axle_common::strength_reduce`.
const AUX_FIELD_MASK: u64 = (1 << SDIV_AUX_FIELD_BITS) - 1;

/// An integer arithmetic node together with its lowered operands.
#[derive(Clone, Copy)]
pub(crate) struct IntArithNode<'a, 'ctx> {
    /// The HIR node carrying sema's facts.
    pub node: &'a HirArithBinary,
    /// The type the node yields.
    pub result_ty: &'a HirType,
    /// The operator and operands, already coerced to `result_ty`.
    pub operands: ArithOperands<Int<'ctx>>,
}

/// Lowers `b.lhs op b.rhs` to the loop-invariant magic-multiply (`Some`) or
/// keeps the hardware `idiv` (`None`). The magic applies only to a signed `i64`
/// `/` `%` whose:
///
/// * node carries a [`axle_hir_core::verdict::DivGuard`] that `uses_magic_multiply` (the
///   divisor is invariant in its loop);
/// * divisor is *not* a compile-time constant (a constant lowers better, at
///   every opt level, through `const_int_div_strength_reduce`);
/// * operands are not both proven `>= 0`: [`div_guard::plan`] lowers that
///   array-index case to `udiv`/`urem` with its guard elision, whose
///   `assume(idx >= 0)` the magic branch would break. A dividend proven
///   `>= 0` over an unproven divisor stays signed and is eligible;
/// * opt level hoists the pure magic prep (`wants_runtime_div_magic`); and
/// * the target both folds the leaf and returns `{i64,i64}` in registers
///   (`CodegenOptions::runtime_div_magic_ok`: host, non-Win64). Elsewhere the
///   call would pull the monolithic `libaxle_runtime.a` (cross) or hit an `sret`
///   ABI mismatch (Win64), so the hardware `idiv` stays.
pub(crate) fn try_lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    node: IntArithNode<'_, 'ctx>,
) -> Result<Option<Int<'ctx>>, CodegenError> {
    if !node.qualifies_for_runtime_magic(cg) {
        return Ok(None);
    }
    Ok(Some(runtime_magic_div(cg, node.operands)?))
}

impl IntArithNode<'_, '_> {
    /// Every clause of [`try_lower`]'s contract, in its order. The clauses
    /// short-circuit: [`div_guard::plan`] and the operand's constant read run
    /// only once the node is a signed `i64` division.
    fn qualifies_for_runtime_magic(&self, cg: &ProgramCodegen<'_, '_>) -> bool {
        self.is_i64_division()
            && self.plans_signed_division()
            && cg.opts.runtime_div_magic_ok
            && cg.opts.opt_level.wants_runtime_div_magic()
            && self.divisor_is_loop_invariant()
            && self.divisor_is_runtime_value()
    }

    /// A `/` or `%` yielding `i64`: the only width the helper's table covers.
    fn is_i64_division(&self) -> bool {
        matches!(self.node.op, ArithOp::Div | ArithOp::Mod)
            && matches!(self.result_ty, HirType::I64)
    }

    /// Whether the guard plan keeps the division signed: operands both proven
    /// `>= 0` lower to `udiv`/`urem`, which the magic branch would break.
    fn plans_signed_division(&self) -> bool {
        div_guard::plan(self.node).signedness.is_signed()
    }

    /// Sema's verdict that the divisor does not change across its loop.
    fn divisor_is_loop_invariant(&self) -> bool {
        (*self.node.div_facts().guard).uses_magic_multiply()
    }

    /// A compile-time constant divisor lowers better through
    /// `const_int_div_strength_reduce`.
    fn divisor_is_runtime_value(&self) -> bool {
        self.operands.rhs.sign_extended().is_none()
    }
}

/// Emits a signed `i64` `l op r` with a loop-invariant divisor `r` as the
/// magic-multiply / small-divisor unswitch of the module docs; `op` is `Div` or
/// `Mod`.
pub(crate) fn runtime_magic_div<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operands: ArithOperands<Int<'ctx>>,
) -> Result<Int<'ctx>, CodegenError> {
    let r = operands.rhs;
    let i64_ty = cg.types().int(IntBits::B64);
    // `|r| ≥ 2` ⇔ `r < −1 ∨ r > 1`: the cases the helper has no magic for are out.
    let neg_one = i64_ty.const_all_ones();
    let one = cg.ir().const_exact(i64_ty, 1)?;
    let below = cg.ir().int_compare(
        IntCmp::signed(OrderRel::Lt),
        r,
        neg_one,
        labels::LL_MAGIC_ELIGIBLE,
    )?;
    let above = cg.ir().int_compare(
        IntCmp::signed(OrderRel::Gt),
        r,
        one,
        labels::LL_MAGIC_ELIGIBLE,
    )?;
    let eligible = cg.ir().cond_or(below, above, labels::LL_MAGIC_ELIGIBLE)?;

    let region = CondBranch::open(
        &cg.ir(),
        eligible,
        CondBranchLabels {
            then: labels::LL_MAGIC_BB,
            els: labels::LL_MAGIC_SMALL_BB,
            join: labels::LL_MAGIC_MERGE_BB,
        },
    )?;

    // Magic path: `|r| ≥ 2`, so no UB guard is needed.
    let magic_res = emit_magic(cg, operands)?;
    let region = region.otherwise(&cg.ir(), Some(magic_res.into()))?;

    // Small path: `r ∈ {−1, 0, 1}` takes the ordinary guarded `idiv`. The guard
    // appends blocks, so the φ edge is not the arm's entry block; the value is
    // sealed from wherever the builder ends up.
    let small_plan = DivPlan {
        clauses: DivGuardClauses::Full,
        signedness: ScalarSignedness::Signed,
    };
    let small_res = arith_int(cg, operands, small_plan)?;
    let phi = region.seal(
        &cg.ir(),
        i64_ty.into(),
        Some(small_res.into()),
        labels::LL_MAGIC_RESULT,
    )?;

    downcast::expect_int(phi, "magic/idiv unswitch φ merges two i64 quotients")
        .map_err(CodegenError::from)
}

/// Calls `axle_sdiv_magic(r)`, unpacks `(M, shift, add)`, and assembles the
/// quotient or remainder through the `mulhi_signed` + `shift_and_signbit`
/// helpers of the constant path.
fn emit_magic<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operands: ArithOperands<Int<'ctx>>,
) -> Result<Int<'ctx>, CodegenError> {
    let ArithOperands { op, lhs: l, rhs: r } = operands;
    let i64_ty = cg.types().int(IntBits::B64);
    let call = RuntimeCall::shaped(cg, symbol::SDIV_MAGIC, ShapedReturn::WordPair)
        .arg(r)
        .build_basic(labels::LL_MAGIC_CALL)?;
    let agg = downcast::expect_struct(call, "axle_sdiv_magic returns { i64 magic, i64 aux }")?;
    let magic = cg.ir().extract_field(agg, 0, labels::LL_MAGIC_M)?;
    let aux = cg.ir().extract_field(agg, 1, labels::LL_MAGIC_AUX)?;
    let magic = downcast::expect_int(magic, "axle_sdiv_magic field 0 is i64 magic")?;
    let aux = downcast::expect_int(aux, "axle_sdiv_magic field 1 is i64 aux")?;

    // `aux` packs `shift` in byte 0 and `add + 1` in byte 1.
    let byte_mask = i64_ty.const_bits(AUX_FIELD_MASK, SignFill::Zeroed);
    let shift = cg.ir().and(aux, byte_mask, labels::LL_MAGIC_SHIFT)?;
    let add_offset = cg
        .ir()
        .const_exact(i64_ty, i128::from(SDIV_AUX_ADD_OFFSET_BITS))?;
    let add_hi =
        cg.ir()
            .right_shift(aux, add_offset, Signedness::Unsigned, labels::LL_MAGIC_ADD)?;
    let add_biased = cg.ir().and(add_hi, byte_mask, labels::LL_MAGIC_ADD)?;
    let add_bias = cg.ir().const_exact(i64_ty, SDIV_AUX_ADD_BIAS)?;
    let add = cg
        .ir()
        .int_sub(add_biased, add_bias, labels::LL_MAGIC_ADD)?;

    // q = mulhiₛ(l, M) + add·l, then the shared shift + sign-bit tail.
    let hi = cg.ir().mulhi_signed(l, magic, labels::LL_MAGIC_MULHI)?;
    let corr = cg.ir().int_mul(add, l, labels::LL_MAGIC_CORR)?;
    let q_corrected = cg.ir().int_add(hi, corr, labels::LL_MAGIC_Q)?;
    let quotient = shift_and_signbit(cg, q_corrected, shift)?;
    match op {
        ArithOp::Div => Ok(quotient),
        ArithOp::Mod => magic_remainder(cg, l, quotient, r),
        ArithOp::Add | ArithOp::Sub | ArithOp::Mul => {
            Err(internal_err(msg::MAGIC_DIVISION_FOR_NON_DIVISION))
        }
    }
}
