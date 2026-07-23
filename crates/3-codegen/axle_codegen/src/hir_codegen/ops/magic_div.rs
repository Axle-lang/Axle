//! Loop-invariant runtime-divisor `/` `%` strength reduction — replace the
//! in-loop hardware `idiv` on a divisor sema proved loop-invariant
//! (`HirProgram::loop_invariant_divisors`, stamped by
//! `hir_analyses::loop_invariant_divisor`) with a magic-multiply whose
//! `(M, shift, add)` are produced **once** by the pure runtime helper
//! `axle_sdiv_magic(d)` and — being `memory(none)` (see the `SDIV_MAGIC` row
//! in `optimization::attrs::runtime_attrs`) — lifted out of the loop by LLVM's
//! LICM. LLVM never strength-reduces a *runtime* divisor on its own (only
//! constants), so this fills that gap for the one shape where it pays: a
//! divisor that does not change across the loop.
//!
//! # Shape
//!
//! `axle_sdiv_magic` returns the magic constants only for `|d| ≥ 2`; for
//! `d ∈ {−1, 0, 1}` no magic exists (identity / negation / trap). So the site
//! is emitted as a divisor-value unswitch — a branch LLVM's loop-unswitching
//! hoists, since `d` is loop-invariant:
//!
//! ```text
//!   if |d| ≥ 2  → magic-multiply (UB-guard-free: d ≠ 0 and d ≠ −1 here)
//!   else        → the ordinary guarded hardware idiv (handles 0 / ±1)
//! ```
//!
//! # Why this is only ever a speed change, never a correctness one
//!
//! The magic path reproduces `sdiv`/`srem` bit-for-bit for every `i64`
//! dividend (proven in `axle_runtime::strength_reduce`'s test and the
//! kernel's `signed_magic_64` tests), and the small-divisor arm is the exact
//! pre-existing guarded lowering. If sema mis-stamped a divisor that in fact
//! varies, the magic prep simply fails to hoist (recomputed per iteration) —
//! slower, never wrong. Gated to `-O1`+ by the caller: at `-O0` LLVM runs no
//! LICM, so the prep would be a per-iteration division-bearing call.

use super::arith::{arith_int, SignedDivGuard};
use super::const_div::{magic_remainder, shift_and_signbit};
use crate::error::CodegenError;
use crate::hir_codegen::runtime::call_builder::{RuntimeCall, RuntimeReturn};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::expect_struct;
use axle_common::abi::symbol;
use axle_hir::{ArithOp, HirExpr, HirNodeId, HirType, ScalarSignedness};
use inkwell::values::IntValue;
use inkwell::IntPredicate;

/// Decide whether the `lhs op rhs` division should lower to the loop-invariant
/// magic-multiply (`Some(result)`) or keep the hardware `idiv` (`None`). The
/// magic applies only to a signed `i64` `/` `%` whose:
///
/// * node sema stamped `loop_invariant_divisors` (divisor invariant in its
///   loop) and did **not** suppress as an array-index idiom (a division
///   truncated to a narrower int — left to the range/nonneg path, whose
///   `assume(idx >= 0)` guard-elision the magic branch would break);
/// * divisor is *not* a compile-time constant (a constant lowers better, at
///   every opt level, through `const_int_div_strength_reduce`);
/// * dividend is not proven `>= 0` (that array-index case prefers the
///   `udiv`/`urem` path with its guard elision);
/// * opt level hoists the pure magic prep (`wants_runtime_div_magic`); and
/// * the target both folds the leaf and returns `{i64,i64}` in registers
///   (`CodegenOptions::runtime_div_magic_ok` — host, non-Win64). Elsewhere the
///   call would pull the monolithic `libaxle_runtime.a` (cross) or hit an
///   `sret` ABI mismatch (Win64); keep the hardware `idiv` there.
#[allow(clippy::too_many_arguments)]
pub(in crate::hir_codegen) fn try_lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    lhs: &HirExpr,
    result_ty: &HirType,
    signedness: ScalarSignedness,
    node_id: HirNodeId,
    li: IntValue<'ctx>,
    ri: IntValue<'ctx>,
) -> Result<Option<IntValue<'ctx>>, CodegenError> {
    let eligible = matches!(op, ArithOp::Div | ArithOp::Mod)
        && matches!(result_ty, HirType::I64)
        && signedness.is_signed()
        && cg.opts.runtime_div_magic_ok
        && !cg.hir.nonneg_values.contains_key(&lhs.id)
        && cg.opts.opt_level.wants_runtime_div_magic()
        && cg.hir.loop_invariant_divisors.contains(&node_id)
        && ri.get_sign_extended_constant().is_none();
    if !eligible {
        return Ok(None);
    }
    Ok(Some(runtime_magic_div(cg, op, li, ri)?))
}

/// Emit a signed `i64` `l op r` where `r` is a loop-invariant divisor, as the
/// magic-multiply / small-divisor unswitch described in the module docs. `op`
/// is `Div` or `Mod`; `l` and `r` are `i64` SSA values.
pub(in crate::hir_codegen) fn runtime_magic_div<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: IntValue<'ctx>,
    r: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    // `|r| ≥ 2` ⇔ `r < −1 ∨ r > 1` — the magic-eligible range (rules out the
    // 0 / ±1 cases the runtime helper returns no magic for).
    let neg_one = i64_ty.const_all_ones();
    let one = i64_ty.const_int(1, false);
    let below = cg
        .ir()
        .int_compare(IntPredicate::SLT, r, neg_one, labels::LL_MAGIC_ELIGIBLE)?;
    let above = cg
        .ir()
        .int_compare(IntPredicate::SGT, r, one, labels::LL_MAGIC_ELIGIBLE)?;
    let eligible = cg.ir().or(below, above, labels::LL_MAGIC_ELIGIBLE)?;

    let magic_bb = cg.ir().append(labels::LL_MAGIC_BB)?;
    let small_bb = cg.ir().append(labels::LL_MAGIC_SMALL_BB)?;
    let merge_bb = cg.ir().append(labels::LL_MAGIC_MERGE_BB)?;
    cg.ir().cond_br(eligible, magic_bb, small_bb)?;

    // ── magic path (|r| ≥ 2, UB-guard-free) ──────────────────────────────────
    cg.ir().position(magic_bb);
    let magic_res = emit_magic(cg, op, l, r)?;
    // The magic sequence emits no blocks, so the branch/φ edge is `magic_bb`.
    cg.ir().br(merge_bb)?;

    // ── small path (r ∈ {−1, 0, 1}) → the ordinary guarded idiv ───────────────
    cg.ir().position(small_bb);
    let small_res = arith_int(cg, op, l, r, ScalarSignedness::Signed, SignedDivGuard::Emit)?;
    // `arith_int` emits the divisor guard, which appends its own blocks; the
    // edge into the φ is therefore whatever block is current now, not `small_bb`.
    let small_end = cg
        .ir()
        .insert_block()
        .ok_or_else(|| crate::error::internal_err(labels::LL_MAGIC_SMALL_BB))?;
    cg.ir().br(merge_bb)?;

    cg.ir().position(merge_bb);
    let phi = cg.ir().phi(
        i64_ty.into(),
        &[(magic_res.into(), magic_bb), (small_res.into(), small_end)],
        labels::LL_MAGIC_RESULT,
    )?;
    axle_codegen_kernel::expect_int(phi, "magic/idiv unswitch φ merges two i64 quotients")
        .map_err(CodegenError::from)
}

/// The magic-multiply itself: call `axle_sdiv_magic(r)`, unpack `(M, shift,
/// add)`, and assemble the quotient (Div) or remainder (Mod) through the same
/// `mulhi_signed` + `shift_and_signbit` helpers the constant path uses.
fn emit_magic<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    l: IntValue<'ctx>,
    r: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    // `struct SdivMagic { i64 magic; i64 aux; }` — two INTEGER eightbytes,
    // returned in rax:rdx, matching the runtime's `#[repr(C)]` layout.
    let ret_ty = cg
        .context
        .struct_type(&[i64_ty.into(), i64_ty.into()], false);
    let call = RuntimeCall::new(cg, symbol::SDIV_MAGIC, RuntimeReturn::Basic(ret_ty.into()))
        .arg_int(r)
        .build_basic(labels::LL_MAGIC_CALL)?;
    let agg = expect_struct(call, "axle_sdiv_magic returns { i64 magic, i64 aux }")?;
    let magic = cg.ir().extract_value(agg, 0, labels::LL_MAGIC_M)?;
    let aux = cg.ir().extract_value(agg, 1, labels::LL_MAGIC_AUX)?;
    let magic = axle_codegen_kernel::expect_int(magic, "axle_sdiv_magic field 0 is i64 magic")?;
    let aux = axle_codegen_kernel::expect_int(aux, "axle_sdiv_magic field 1 is i64 aux")?;

    // `aux` packs `shift` in byte 0 and `add + 1` in byte 1 (so `add ∈ {−1,0,1}`
    // survives as an unsigned byte). Unpack both.
    let byte_mask = i64_ty.const_int(0xff, false);
    let shift = cg.ir().and(aux, byte_mask, labels::LL_MAGIC_SHIFT)?;
    let eight = i64_ty.const_int(8, false);
    let add_hi = cg
        .ir()
        .right_shift(aux, eight, false, labels::LL_MAGIC_ADD)?;
    let add_biased = cg.ir().and(add_hi, byte_mask, labels::LL_MAGIC_ADD)?;
    let one = i64_ty.const_int(1, false);
    let add = cg.ir().int_sub(add_biased, one, labels::LL_MAGIC_ADD)?;

    // q = mulhiₛ(l, M) + add·l, then the shared shift + sign-bit tail.
    let hi = cg.ir().mulhi_signed(l, magic, labels::LL_MAGIC_MULHI)?;
    let corr = cg.ir().int_mul(add, l, labels::LL_MAGIC_CORR)?;
    let q_corrected = cg.ir().int_add(hi, corr, labels::LL_MAGIC_Q)?;
    let quotient = shift_and_signbit(cg, q_corrected, shift)?;
    match op {
        ArithOp::Div => Ok(quotient),
        ArithOp::Mod => magic_remainder(cg, l, quotient, r),
        // The caller only routes `Div`/`Mod` here.
        _ => Ok(quotient),
    }
}
