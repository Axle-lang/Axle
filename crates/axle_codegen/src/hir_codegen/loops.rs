//! Unified loop lowering for `while` / `do-while` / `for`.
//!
//! [`HirLoopBuilder`] captures the variation as [`LoopShape`] and
//! runs the shared plumbing in one place: allocate basic blocks,
//! seed the pre-header branch, position on the condition block,
//! push a [`LoopContext`], lower the body, conditionally branch
//! back, land on the exit block.

use super::stmt::lower_block;
use super::LoopContext;
use super::ProgramCodegen;
use crate::error::{internal_err, CodegenError};
use crate::labels;
use axle_hir::{HirBlock, HirExpr, HirStmt};

/// Which kind of loop is being lowered. Determines where the
/// condition lives and where `continue` branches.
#[derive(Clone, Copy, Debug)]
pub(super) enum LoopShape {
    /// `while (cond) { body }` — condition in the header block;
    /// `continue` branches to the header.
    While,
    /// `do { body } while (cond)` — body first, condition after;
    /// `continue` branches to the condition block.
    DoWhile,
    /// `for (init; cond; update) { body }` — init before the
    /// header, condition in the header, optional update block;
    /// `continue` branches to the update block (or header if
    /// there is no update).
    For,
}

pub(super) struct HirLoopBuilder<'cg, 'ctx, 'hir, 'r> {
    cg: &'cg mut ProgramCodegen<'ctx, 'hir>,
    shape: LoopShape,
    init: Option<&'r HirStmt>,
    condition: Option<&'r HirExpr>,
    update: Option<&'r HirExpr>,
}

impl<'cg, 'ctx, 'hir, 'r> HirLoopBuilder<'cg, 'ctx, 'hir, 'r> {
    pub(super) fn new(cg: &'cg mut ProgramCodegen<'ctx, 'hir>, shape: LoopShape) -> Self {
        Self {
            cg,
            shape,
            init: None,
            condition: None,
            update: None,
        }
    }

    pub(super) fn with_init(mut self, init: &'r HirStmt) -> Self {
        self.init = Some(init);
        self
    }

    pub(super) fn with_condition(mut self, condition: &'r HirExpr) -> Self {
        self.condition = Some(condition);
        self
    }

    pub(super) fn with_update(mut self, update: &'r HirExpr) -> Self {
        self.update = Some(update);
        self
    }

    /// Emit the full loop — BBs, terminators, body, and the break /
    /// continue context — then leave the builder positioned on the
    /// exit block so subsequent statements drop in naturally.
    pub(super) fn build(self, body: &HirBlock) -> Result<(), CodegenError> {
        let Self {
            cg,
            shape,
            init,
            condition,
            update,
        } = self;

        if let Some(i) = init {
            super::stmt::lower(cg, i)?;
        }

        let function = cg.current_function()?;
        let (header_label, body_label, exit_label) = labels_for(shape);
        let header_bb = cg.context.append_basic_block(function, header_label);
        let body_bb = cg.context.append_basic_block(function, body_label);
        let update_bb = if matches!(shape, LoopShape::For) && update.is_some() {
            Some(
                cg.context
                    .append_basic_block(function, labels::LL_FOR_UPDATE),
            )
        } else {
            None
        };
        let exit_bb = cg.context.append_basic_block(function, exit_label);

        // Pre-header: jump into whichever block evaluates first.
        let first = match shape {
            LoopShape::While | LoopShape::For => header_bb,
            LoopShape::DoWhile => body_bb,
        };
        cg.builder.build_unconditional_branch(first)?;

        // Header / condition block.
        cg.builder.position_at_end(header_bb);
        match shape {
            LoopShape::While | LoopShape::For => {
                let cond = match condition {
                    Some(c) => cg.lower_expr(c)?.into_int_value(),
                    // Infinite loop — fall through to the body.
                    None => cg.const_bool(true),
                };
                cg.builder
                    .build_conditional_branch(cond, body_bb, exit_bb)?;
            }
            LoopShape::DoWhile => {
                // The header block is the post-body condition. We
                // emit the cond + back-edge here so the body can
                // `continue` to it.
                let cond_expr = condition
                    .ok_or_else(|| internal_err("do-while requires a condition expression"))?;
                let cond = cg.lower_expr(cond_expr)?.into_int_value();
                cg.builder
                    .build_conditional_branch(cond, body_bb, exit_bb)?;
            }
        }

        // Body — push the loop context so break / continue resolve.
        cg.builder.position_at_end(body_bb);
        let continue_target = match shape {
            LoopShape::While => header_bb,
            LoopShape::DoWhile => header_bb, // header is the cond block here
            LoopShape::For => update_bb.unwrap_or(header_bb),
        };
        cg.state.loop_stack.push(LoopContext {
            continue_block: continue_target,
            break_block: exit_bb,
        });
        lower_block(cg, body)?;
        cg.state.loop_stack.pop();
        if !cg.current_block_is_terminated() {
            cg.builder.build_unconditional_branch(continue_target)?;
        }

        // Update block (for-loop only).
        if let Some(ub) = update_bb {
            cg.builder.position_at_end(ub);
            if let Some(u) = update {
                let _ = cg.lower_expr(u)?;
            }
            cg.builder.build_unconditional_branch(header_bb)?;
        }

        cg.builder.position_at_end(exit_bb);
        Ok(())
    }
}

fn labels_for(shape: LoopShape) -> (&'static str, &'static str, &'static str) {
    match shape {
        LoopShape::While => (
            labels::LL_WHILE_HEADER,
            labels::LL_WHILE_BODY,
            labels::LL_WHILE_EXIT,
        ),
        LoopShape::DoWhile => (labels::LL_DO_COND, labels::LL_DO_BODY, labels::LL_DO_EXIT),
        LoopShape::For => (
            labels::LL_FOR_HEADER,
            labels::LL_FOR_BODY,
            labels::LL_FOR_EXIT,
        ),
    }
}

// ── Public entry points ────────────────────────────────────────────

pub(super) fn while_stmt<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    w: &axle_hir::HirWhileStmt,
) -> Result<(), CodegenError> {
    HirLoopBuilder::new(cg, LoopShape::While)
        .with_condition(&w.condition)
        .build(&w.body)
}

pub(super) fn do_while<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    dw: &axle_hir::HirDoWhileStmt,
) -> Result<(), CodegenError> {
    HirLoopBuilder::new(cg, LoopShape::DoWhile)
        .with_condition(&dw.condition)
        .build(&dw.body)
}

pub(super) fn for_loop<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fl: &axle_hir::HirForLoopStmt,
) -> Result<(), CodegenError> {
    let mut b = HirLoopBuilder::new(cg, LoopShape::For);
    if let Some(i) = fl.init.as_deref() {
        b = b.with_init(i);
    }
    if let Some(c) = fl.condition.as_ref() {
        b = b.with_condition(c);
    }
    if let Some(u) = fl.update.as_ref() {
        b = b.with_update(u);
    }
    b.build(&fl.body)
}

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
pub(super) fn for_of_range<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    pattern: &axle_hir::HirForPattern,
    iterable: &HirExpr,
    elem_ty: &axle_hir::HirType,
    body: &HirBlock,
) -> Result<(), CodegenError> {
    let (local_id, range) = unpack_range_pattern(pattern, iterable)?;
    let ll_elem = cg.type_mapper.map(elem_ty)?;
    let induction = emit_range_init(cg, local_id, ll_elem, elem_ty, &range.lo)?;

    let function = cg.current_function()?;
    let header_bb = cg
        .context
        .append_basic_block(function, labels::LL_FOR_HEADER);
    let body_bb = cg.context.append_basic_block(function, labels::LL_FOR_BODY);
    let update_bb = cg
        .context
        .append_basic_block(function, labels::LL_FOR_UPDATE);
    let exit_bb = cg.context.append_basic_block(function, labels::LL_FOR_EXIT);

    cg.builder.build_unconditional_branch(header_bb)?;
    emit_range_header(
        cg,
        header_bb,
        induction,
        ll_elem,
        elem_ty,
        &range.hi,
        range.inclusive,
        body_bb,
        exit_bb,
    )?;
    emit_range_body(cg, body_bb, body, update_bb, exit_bb)?;
    emit_range_update(cg, update_bb, induction, ll_elem, header_bb)?;

    cg.builder.position_at_end(exit_bb);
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

/// Step 2 — alloca the induction slot in the entry BB, store
/// `lo` into it, and bind it as the for-of local. Returning the
/// pointer keeps it in scope across the header/body/update BBs.
fn emit_range_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    local_id: axle_hir::LocalId,
    ll_elem: inkwell::types::BasicTypeEnum<'ctx>,
    elem_ty: &axle_hir::HirType,
    lo_expr: &HirExpr,
) -> Result<inkwell::values::PointerValue<'ctx>, CodegenError> {
    let induction = cg.build_entry_alloca(ll_elem, labels::LL_FOR_BIND)?;
    cg.state.locals.insert(local_id.0, induction);
    let lo_val = cg.lower_expr(lo_expr)?;
    // Coerce lo to the slot's int type so `store` doesn't widen
    // silently when literals hit the i32 default but the element
    // type is i64.
    let lo_val = super::numeric::coerce_numeric(cg, lo_val, elem_ty)?;
    cg.builder.build_store(induction, lo_val)?;
    Ok(induction)
}

/// Step 4 — header BB: load `i`, compare with `hi`, conditional
/// branch to `body_bb` (continue) or `exit_bb` (loop done). The
/// `inclusive` flag picks `<=` vs `<`.
#[allow(clippy::too_many_arguments)]
fn emit_range_header<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    header_bb: inkwell::basic_block::BasicBlock<'ctx>,
    induction: inkwell::values::PointerValue<'ctx>,
    ll_elem: inkwell::types::BasicTypeEnum<'ctx>,
    elem_ty: &axle_hir::HirType,
    hi_expr: &HirExpr,
    inclusive: bool,
    body_bb: inkwell::basic_block::BasicBlock<'ctx>,
    exit_bb: inkwell::basic_block::BasicBlock<'ctx>,
) -> Result<(), CodegenError> {
    cg.builder.position_at_end(header_bb);
    let i_now = cg
        .builder
        .build_load(ll_elem, induction, labels::LL_LOOP_IND_LOAD)?
        .into_int_value();
    let hi_val = cg.lower_expr(hi_expr)?;
    let hi_val = super::numeric::coerce_numeric(cg, hi_val, elem_ty)?;
    let hi_int = hi_val.into_int_value();
    let pred = if inclusive {
        inkwell::IntPredicate::SLE
    } else {
        inkwell::IntPredicate::SLT
    };
    let cond = cg
        .builder
        .build_int_compare(pred, i_now, hi_int, labels::LL_LOOP_IND_CMP)?;
    cg.builder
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
    cg.builder.position_at_end(body_bb);
    cg.state.loop_stack.push(LoopContext {
        continue_block: update_bb,
        break_block: exit_bb,
    });
    lower_block(cg, body)?;
    cg.state.loop_stack.pop();
    if !cg.current_block_is_terminated() {
        cg.builder.build_unconditional_branch(update_bb)?;
    }
    Ok(())
}

/// Step 6 — update BB: `i = i + 1`, branch back to header. The
/// step is hardcoded to 1; ranges with custom step would need a
/// new HIR shape.
fn emit_range_update<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    update_bb: inkwell::basic_block::BasicBlock<'ctx>,
    induction: inkwell::values::PointerValue<'ctx>,
    ll_elem: inkwell::types::BasicTypeEnum<'ctx>,
    header_bb: inkwell::basic_block::BasicBlock<'ctx>,
) -> Result<(), CodegenError> {
    cg.builder.position_at_end(update_bb);
    let i_now = cg
        .builder
        .build_load(ll_elem, induction, labels::LL_LOOP_IND_LOAD)?
        .into_int_value();
    let one = i_now.get_type().const_int(1, false);
    let next = cg
        .builder
        .build_int_add(i_now, one, labels::LL_LOOP_IND_INC)?;
    cg.builder.build_store(induction, next)?;
    cg.builder.build_unconditional_branch(header_bb)?;
    Ok(())
}
