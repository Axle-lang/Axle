//! `for-of` / `for-in` over a [`HirType::Range`] iterable.
//!
//! Specialised loop lowering for the only iterable shape Axle
//! supports today: a `RangeBinary` (`lo..hi` / `lo..=hi`).
//! Synthesises the canonical
//!   `induction = lo; while induction < hi { body; induction += 1; }`
//! pipeline using the [`super::HirLoopBuilder`].

use super::super::stmt::lower_block;
use super::super::{LoopContext, ProgramCodegen};
use crate::error::{internal_err, CodegenError};
use crate::labels;
use axle_hir::{HirBlock, HirExpr};
use inkwell::values::BasicValueEnum;

/// Lower `for x of (lo..hi)` / `for x in (lo..hi)` when the iterable
/// is a `HirType::Range(_)` whose producing expression is a
/// `HirExprKind::RangeBinary`. Emits the canonical
///   induction = lo; while induction < hi { body; induction += 1; }
/// shape using the loop builder so break / continue resolve to the
/// expected blocks.
///
/// Falls back to `Err(internal_err(...))` when the iterable isn't the
/// expected RangeBinary shape — sema must only route here if it is.
///
/// Pipeline (each step is a small helper below):
///
/// 1. [`unpack_range_pattern`] — destructure `pattern` + `iterable`
///    into the induction `LocalId` and the `HirRangeBinary`.
/// 2. [`emit_range_init`]      — alloca induction slot + store `lo`.
/// 3. Append the four BBs (`header`, `body`, `update`, `exit`).
/// 4. [`emit_range_header`]    — load `i`, compare against `hi`,
///    branch to body or exit.
/// 5. [`emit_range_body`]      — push loop ctx, lower body, branch
///    to update.
/// 6. [`emit_range_update`]    — `i = i + 1`, branch to header.
pub(in crate::hir_codegen) fn for_of_range<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    pattern: &axle_hir::HirForPattern,
    iterable: &HirExpr,
    elem_ty: &axle_hir::HirType,
    body: &HirBlock,
) -> Result<(), CodegenError> {
    let (local_id, range) = unpack_range_pattern(pattern, iterable)?;
    let ll_elem = cg.mcg.type_mapper.map(elem_ty)?;

    // Sema marks the for-of induction variable `Const` (mutate
    // check, Phase 2.4) — it's bound once per iteration and never
    // written. That lets us skip the alloca + load triple and
    // carry `i` as a phi-driven SSA value through the loop bodies.
    // Same shape mem2reg produces at -O1+.
    let lo_val = cg.lower_expr(&range.lo)?;
    let lo_val = super::super::numeric::coerce_numeric(cg, lo_val, elem_ty)?;
    let preheader_bb = cg
        .mcg
        .builder
        .get_insert_block()
        .ok_or_else(|| internal_err("for_of_range: no insert block"))?;

    let function = cg.current_function()?;
    let header_bb = cg
        .context
        .append_basic_block(function, labels::LL_FOR_HEADER);
    let body_bb = cg.context.append_basic_block(function, labels::LL_FOR_BODY);
    let update_bb = cg
        .context
        .append_basic_block(function, labels::LL_FOR_UPDATE);
    let exit_bb = cg.context.append_basic_block(function, labels::LL_FOR_EXIT);

    cg.mcg.builder.build_unconditional_branch(header_bb)?;

    // Header: build the empty phi first so the body sees `i` as a
    // direct SSA value, then emit the bounds compare + branch.
    cg.mcg.builder.position_at_end(header_bb);
    let phi = cg
        .mcg
        .builder
        .build_phi(ll_elem, labels::LL_LOOP_IND_LOAD)?;
    let i_value: BasicValueEnum<'ctx> = phi.as_basic_value();
    cg.state
        .locals
        .insert(local_id.0, super::super::slot::LocalSlot::Direct(i_value));
    emit_range_compare(
        cg,
        i_value,
        elem_ty,
        &range.hi,
        range.inclusive,
        body_bb,
        exit_bb,
    )?;

    emit_range_body(cg, body_bb, body, update_bb, exit_bb)?;
    let next_value = emit_range_update(cg, update_bb, i_value, header_bb)?;

    // Phi can only be wired once both predecessors exist — preheader
    // already terminates with the unconditional branch above; update
    // just terminated with its own branch back to header.
    phi.add_incoming(&[(&lo_val, preheader_bb), (&next_value, update_bb)]);

    // The induction variable is out of scope past the loop exit.
    cg.state.locals.remove(&local_id.0);
    cg.mcg.builder.position_at_end(exit_bb);
    Ok(())
}

/// Step 1 — destructure for-of pattern + RangeBinary iterable.
/// Sema must only route a RangeBinary to this lowering, so a
/// non-Range iterable is a sema bug surfaced as Internal.
fn unpack_range_pattern<'a>(
    pattern: &axle_hir::HirForPattern,
    iterable: &'a HirExpr,
) -> Result<(axle_hir::LocalId, &'a axle_hir::HirRangeBinary), CodegenError> {
    use axle_hir::{HirExprKind, HirForPattern};
    let local_id = match pattern {
        HirForPattern::Identifier(id) => *id,
        HirForPattern::Destructure(_) => {
            return Err(internal_err(
                "destructuring for-of over Range is not supported",
            ));
        }
    };
    let range = match &iterable.kind {
        HirExprKind::RangeBinary(r) => r,
        _ => {
            return Err(internal_err("for_of_range iterable is not a RangeBinary"));
        }
    };
    Ok((local_id, range))
}

/// Header step — emit `i < hi` (or `i <= hi`) in the current
/// block and branch to `body_bb` / `exit_bb`. The phi for `i` was
/// already created by the caller; we just consume its SSA value.
#[allow(clippy::too_many_arguments)]
fn emit_range_compare<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    i_value: BasicValueEnum<'ctx>,
    elem_ty: &axle_hir::HirType,
    hi_expr: &HirExpr,
    inclusive: bool,
    body_bb: inkwell::basic_block::BasicBlock<'ctx>,
    exit_bb: inkwell::basic_block::BasicBlock<'ctx>,
) -> Result<(), CodegenError> {
    let hi_val = cg.lower_expr(hi_expr)?;
    let hi_val = super::super::numeric::coerce_numeric(cg, hi_val, elem_ty)?;
    let pred = if inclusive {
        inkwell::IntPredicate::SLE
    } else {
        inkwell::IntPredicate::SLT
    };
    let cond = cg.mcg.builder.build_int_compare(
        pred,
        i_value.into_int_value(),
        hi_val.into_int_value(),
        labels::LL_LOOP_IND_CMP,
    )?;
    cg.mcg
        .builder
        .build_conditional_branch(cond, body_bb, exit_bb)?;
    Ok(())
}

/// Step 5 — body BB: push the loop context (so `break`/`continue`
/// land on the right BBs), lower the body, branch to `update_bb`
/// unless the body already terminated (inner return / throw).
fn emit_range_body<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    body_bb: inkwell::basic_block::BasicBlock<'ctx>,
    body: &HirBlock,
    update_bb: inkwell::basic_block::BasicBlock<'ctx>,
    exit_bb: inkwell::basic_block::BasicBlock<'ctx>,
) -> Result<(), CodegenError> {
    cg.mcg.builder.position_at_end(body_bb);
    cg.state.loop_stack.push(LoopContext {
        continue_block: update_bb,
        break_block: exit_bb,
    });
    lower_block(cg, body)?;
    cg.state.loop_stack.pop();
    if !cg.current_block_is_terminated() {
        cg.mcg.builder.build_unconditional_branch(update_bb)?;
    }
    Ok(())
}

/// Update step — emit `next = i + 1` in `update_bb` and branch
/// back to `header_bb`. Returns the SSA value of `next` so the
/// caller can wire it as the second incoming edge of the header
/// phi node. Step is hardcoded to 1; non-1 strides would need a
/// new HIR shape.
fn emit_range_update<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    update_bb: inkwell::basic_block::BasicBlock<'ctx>,
    i_value: BasicValueEnum<'ctx>,
    header_bb: inkwell::basic_block::BasicBlock<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    cg.mcg.builder.position_at_end(update_bb);
    let i_int = i_value.into_int_value();
    let one = i_int.get_type().const_int(1, false);
    let next = cg
        .mcg
        .builder
        .build_int_add(i_int, one, labels::LL_LOOP_IND_INC)?;
    cg.mcg.builder.build_unconditional_branch(header_bb)?;
    Ok(next.into())
}
