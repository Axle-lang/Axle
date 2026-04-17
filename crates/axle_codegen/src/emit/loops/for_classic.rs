//! C-style `for (init; cond; update) { body }` codegen.

use crate::codegen::{Codegen, LoopContext};
use crate::error::{CodegenError, llvm_err};
use crate::emit::{error_messages, labels};

impl<'ctx> Codegen<'ctx> {
    pub fn codegen_for_loop(
        &mut self,
        init: &Option<Box<axle_ast::Statement>>,
        condition: &Option<axle_ast::Expression>,
        update: &Option<axle_ast::Expression>,
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        if let Some(init_stmt) = init {
            self.codegen_statement(init_stmt)?;
        }

        let function = self.require_current_function(error_messages::ERR_FOR_OUTSIDE_FUNCTION)?;

        let cond_bb = self.context.append_basic_block(function, labels::FOR_COND);
        let body_bb = self.context.append_basic_block(function, labels::FOR_BODY);
        let update_bb = self
            .context
            .append_basic_block(function, labels::FOR_UPDATE);
        let exit_bb = self.context.append_basic_block(function, labels::FOR_EXIT);

        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BRANCH_UNCONDITIONAL))?;

        // Condition block
        self.builder.position_at_end(cond_bb);
        if let Some(cond) = condition {
            let cond_val = self.codegen_expression(cond)?;
            let cond_bool = cond_val.into_int_value();
            self.builder
                .build_conditional_branch(cond_bool, body_bb, exit_bb)
                .map_err(|_| llvm_err(error_messages::ERR_LOOP_BRANCH_COND))?;
        } else {
            self.builder
                .build_unconditional_branch(body_bb)
                .map_err(|_| llvm_err(error_messages::ERR_LOOP_BRANCH_BODY))?;
        }

        // Body block with break/continue context
        self.builder.position_at_end(body_bb);
        self.loop_context.push(LoopContext {
            continue_block: update_bb,
            break_block: exit_bb,
        });

        self.codegen_statements(&body.statements)?;

        self.loop_context.pop();

        self.ensure_block_branches_to(update_bb)?;

        // Update block
        self.builder.position_at_end(update_bb);
        if let Some(upd) = update {
            self.codegen_expression(upd)?;
        }
        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| llvm_err(error_messages::ERR_LOOP_BRANCH_COND))?;

        self.builder.position_at_end(exit_bb);
        Ok(())
    }
}
