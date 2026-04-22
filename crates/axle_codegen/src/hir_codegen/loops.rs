//! Unified loop lowering (audit v5 Phase E / §16.3).
//!
//! Before this module, `lower_while`, `lower_do_while`, and
//! `lower_for_loop` each repeated the same scaffolding: allocate
//! basic blocks, seed the pre-header branch, position on the
//! condition block, push a [`LoopContext`], lower the body,
//! conditionally branch back, land on the exit block. Three
//! copies, ~30 lines each, diverging only in *which* block holds
//! the condition and where `continue` lands.
//!
//! [`HirLoopBuilder`] captures the variation as [`LoopShape`] and
//! runs the shared plumbing in one place. Adding tracing, fusion,
//! or profiling callbacks later means touching one file instead of
//! four.

use super::stmt::lower_block;
use super::HirCodegen;
use super::LoopContext;
use crate::error::CodegenError;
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
    cg: &'cg mut HirCodegen<'ctx, 'hir>,
    shape: LoopShape,
    init: Option<&'r HirStmt>,
    condition: Option<&'r HirExpr>,
    update: Option<&'r HirExpr>,
}

impl<'cg, 'ctx, 'hir, 'r> HirLoopBuilder<'cg, 'ctx, 'hir, 'r> {
    pub(super) fn new(cg: &'cg mut HirCodegen<'ctx, 'hir>, shape: LoopShape) -> Self {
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
                    None => cg.context.bool_type().const_int(1, false),
                };
                cg.builder
                    .build_conditional_branch(cond, body_bb, exit_bb)?;
            }
            LoopShape::DoWhile => {
                // The header block is the post-body condition. We
                // emit the cond + back-edge here so the body can
                // `continue` to it.
                let cond = cg
                    .lower_expr(condition.expect("do-while requires a condition"))?
                    .into_int_value();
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
        cg.loop_stack.push(LoopContext {
            continue_block: continue_target,
            break_block: exit_bb,
        });
        lower_block(cg, body)?;
        cg.loop_stack.pop();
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
        LoopShape::DoWhile => (
            labels::LL_DO_COND,
            labels::LL_DO_BODY,
            labels::LL_DO_EXIT,
        ),
        LoopShape::For => (
            labels::LL_FOR_HEADER,
            labels::LL_FOR_BODY,
            labels::LL_FOR_EXIT,
        ),
    }
}

// ── Public entry points ────────────────────────────────────────────

pub(super) fn while_stmt<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    w: &axle_hir::HirWhileStmt,
) -> Result<(), CodegenError> {
    HirLoopBuilder::new(cg, LoopShape::While)
        .with_condition(&w.condition)
        .build(&w.body)
}

pub(super) fn do_while<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    dw: &axle_hir::HirDoWhileStmt,
) -> Result<(), CodegenError> {
    HirLoopBuilder::new(cg, LoopShape::DoWhile)
        .with_condition(&dw.condition)
        .build(&dw.body)
}

pub(super) fn for_loop<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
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
