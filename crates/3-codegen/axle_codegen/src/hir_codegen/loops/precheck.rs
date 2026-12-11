//! Hoisted loop bounds prechecks: the once-per-nest trap emitted in a loop's
//! preheader, shared by the `for-of` range engine and the `while` / `for`
//! builder.
//!
//! Sema (`hir_analyses::loop_bounds_hoist`, `hir_passes::auto_vectorize`) has
//! proved every access a [`HirBoundsPrecheck`] speaks for covered by it and
//! flipped those guards to `Elided`. This transcribes the check: the span the
//! group covers over the nest, then its three obligations, `min ≥ 0`,
//! `max + extent ≤ length`, and `max + 1 ≤ index_limit` when sema stamped a
//! limit.
//!
//! The span is formed in the width sema stamped ([`HirBoundsPrecheck::width`]):
//! 64 bits when the operands are narrow enough that no sum can pass `2^63`,
//! else 128, where sema's bounds on the strides and the nest depth
//! (`axle_sema_kernel::induction::span`) keep every sum exact. The checks thus
//! compare the integers the argument is about, not their residues.
//!
//! All of it sits behind the loops' own first tests, one per level and nested
//! as the loops are: when any level runs no iteration, neither the precheck nor
//! any bound of a level inside it is evaluated.

use axle_hir::{HirBoundsPrecheck, HirExpr, HirPrecheckLevel};

use axle_codegen_llvm_kernel::compare::{IntCmp, OrderRel};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::Int;
use axle_codegen_llvm_kernel::regions::{CondGuard, CondGuardLabels, GuardedEdge};
use axle_codegen_llvm_kernel::types::IntRepr;
use axle_codegen_llvm_kernel::widths::SignFill;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::mem;
use crate::hir_codegen::mem::IndexGuard;
use crate::labels;

/// Emits each stamped precheck in the preheader. Each guard leaves the builder on
/// its continuation block, so the last one is where the caller branches into the
/// loop header.
pub(in crate::hir_codegen) fn emit_bounds_prechecks<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    prechecks: &[HirBoundsPrecheck],
) -> Result<(), CodegenError> {
    for pc in prechecks {
        emit_precheck(cg, pc)?;
    }
    Ok(())
}

/// One level's bounds, widened to the span width.
struct WideLevel<'ctx> {
    first: Int<'ctx>,
    limit: Int<'ctx>,
    step: u32,
    stride: i64,
}

/// Emits one precheck behind a guard per level of its nest.
fn emit_precheck<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    pc: &HirBoundsPrecheck,
) -> Result<(), CodegenError> {
    let wide = wide_repr(cg, pc)?;
    if pc.levels.is_empty() {
        return Err(internal_err(msg::PRECHECK_WITHOUT_LEVEL));
    }
    // Each level's bounds are lowered inside the guards of the levels around it:
    // a bound that can trap (a division by zero in an empty nest) must not run
    // where the program never reaches.
    let mut levels = Vec::with_capacity(pc.levels.len());
    let mut guards = Vec::with_capacity(pc.levels.len());
    for level in &pc.levels {
        let level = widen_level(cg, wide, level)?;
        let runs = cg.ir().int_compare(
            IntCmp::signed(OrderRel::Lt),
            level.first,
            level.limit,
            labels::LL_IDX_BOUNDS_CMP,
        )?;
        guards.push(CondGuard::open(
            &cg.ir(),
            runs,
            GuardedEdge::WhenTrue,
            CondGuardLabels {
                work: labels::LL_IDX_NONVACUOUS_BB,
                join: labels::LL_IDX_NONVACUOUS_JOIN_BB,
            },
        )?);
        levels.push(level);
    }

    let base = widen(cg, wide, &pc.base)?;
    let (min, max) = span(
        cg,
        NestSpan {
            base,
            levels: &levels,
            pc,
        },
    )?;
    let len = mem::stamped_array_len(cg, &pc.receiver, pc.len_source)?;
    let wide_len = cg.ir().int_s_extend(len, wide, labels::LL_SEXT)?;

    let zero = constant(wide, 0);
    let below_zero = BoundsTrap {
        cmp: IntCmp::signed(OrderRel::Lt),
        lhs: min,
        rhs: zero,
        len,
    };
    trap_when(cg, below_zero)?;
    let reach = cg
        .ir()
        .int_add(max, constant(wide, i64::from(pc.extent)), labels::LL_ADD)?;
    let past_length = BoundsTrap {
        cmp: IntCmp::signed(OrderRel::Gt),
        lhs: reach,
        rhs: wide_len,
        len,
    };
    trap_when(cg, past_length)?;
    if let Some(limit) = pc.index_limit {
        let past = cg.ir().int_add(max, constant(wide, 1), labels::LL_ADD)?;
        let past_limit = BoundsTrap {
            cmp: IntCmp::signed(OrderRel::Gt),
            lhs: past,
            rhs: constant(wide, limit),
            len,
        };
        trap_when(cg, past_limit)?;
    }

    for guard in guards.into_iter().rev() {
        guard.close(&cg.ir())?;
    }
    Ok(())
}

fn wide_repr<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    pc: &HirBoundsPrecheck,
) -> Result<IntRepr<'ctx>, CodegenError> {
    cg.types()
        .int_of_width(pc.width.bits())
        .ok_or_else(|| internal_err(msg::PRECHECK_SPAN_WIDTH_UNAVAILABLE))
}

fn constant(repr: IntRepr<'_>, value: i64) -> Int<'_> {
    repr.const_bits(value as u64, SignFill::of_signed(i128::from(value)))
}

/// Lowers `expr` and extends it to the span width by its own signedness, which
/// yields the integer it denotes whatever its type.
fn widen<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    wide: IntRepr<'ctx>,
    expr: &HirExpr,
) -> Result<Int<'ctx>, CodegenError> {
    let value = cg.lower_expr(expr)?;
    let value = downcast::expect_int(value, "a precheck operand is an integer")?;
    cg.match_int_width(value, wide, expr.ty.scalar_signedness())
}

fn widen_level<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    wide: IntRepr<'ctx>,
    level: &HirPrecheckLevel,
) -> Result<WideLevel<'ctx>, CodegenError> {
    Ok(WideLevel {
        first: widen(cg, wide, &level.first)?,
        limit: widen(cg, wide, &level.limit)?,
        step: level.step,
        stride: level.stride,
    })
}

/// The widened base of the access and each level's widened bounds, the nest a
/// group's span is formed over.
struct NestSpan<'a, 'ctx> {
    base: Int<'ctx>,
    levels: &'a [WideLevel<'ctx>],
    pc: &'a HirBoundsPrecheck,
}

/// `(min, max)` of the group over the nest:
/// `base + window + Σ stride · (T − 1)`, the negative strides lowering the
/// minimum and the positive ones raising the maximum.
fn span<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    nest: NestSpan<'_, 'ctx>,
) -> Result<(Int<'ctx>, Int<'ctx>), CodegenError> {
    let NestSpan { base, levels, pc } = nest;
    let wide = base.repr();
    let mut min = cg
        .ir()
        .int_add(base, constant(wide, pc.window.lo), labels::LL_IDX_SPAN_MIN)?;
    let mut max = cg
        .ir()
        .int_add(base, constant(wide, pc.window.hi), labels::LL_IDX_SPAN_MAX)?;
    for level in levels {
        if level.stride == 0 {
            continue;
        }
        let last = last_iteration(cg, level)?;
        let reach = cg
            .ir()
            .int_mul(last, constant(wide, level.stride), labels::LL_MUL)?;
        if level.stride < 0 {
            min = cg.ir().int_add(min, reach, labels::LL_IDX_SPAN_MIN)?;
        } else {
            max = cg.ir().int_add(max, reach, labels::LL_IDX_SPAN_MAX)?;
        }
    }
    Ok((min, max))
}

/// `T − 1 = (limit − first − 1) / step`, the number of the level's last
/// iteration. Emitted where the level is known to run, so the dividend is
/// non-negative and the division unsigned.
fn last_iteration<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    level: &WideLevel<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let wide = level.limit.repr();
    let distance = cg.ir().int_sub(level.limit, level.first, labels::LL_SUB)?;
    let before_last = cg
        .ir()
        .int_sub(distance, constant(wide, 1), labels::LL_SUB)?;
    if level.step == 1 {
        return Ok(before_last);
    }
    Ok(cg.ir().int_unsigned_div(
        before_last,
        constant(wide, i64::from(level.step)),
        labels::LL_IDX_SPAN_LAST,
    )?)
}

/// A comparison that traps when it holds, and the array length the report names.
struct BoundsTrap<'ctx> {
    cmp: IntCmp,
    lhs: Int<'ctx>,
    rhs: Int<'ctx>,
    len: Int<'ctx>,
}

/// Trap when `lhs <cmp> rhs`. The report carries the array's length; the index
/// it names is the span's extreme, truncated to the runtime's width.
fn trap_when<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    trap: BoundsTrap<'ctx>,
) -> Result<(), CodegenError> {
    let BoundsTrap { cmp, lhs, rhs, len } = trap;
    let bad = cg
        .ir()
        .int_compare(cmp, lhs, rhs, labels::LL_IDX_BOUNDS_CMP)?;
    let reported = cg.ir().int_truncate(lhs, len.repr(), labels::LL_TRUNC)?;
    mem::emit_bounds_trap(
        cg,
        IndexGuard::Condition {
            bad,
            index: reported,
            len,
        },
    )?;
    Ok(())
}

#[cfg(test)]
#[path = "precheck_tests.rs"]
mod tests;
