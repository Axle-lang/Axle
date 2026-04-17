//! `while cond { body }` codegen.

use crate::codegen::{Codegen, LoopContext};
use crate::error::{CodegenError, llvm_err};
use crate::emit::{error_messages, labels};

impl<'ctx> Codegen<'ctx> {
    /// Codegen for while loops with break/continue support.
    pub fn codegen_while_loop(
        &mut self,
        condition: &axle_ast::Expression,
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        let function = self.require_current_function(error_messages::ERR_WHILE_OUTSIDE_FUNCTION)?;

        let cond_bb = self
            .context
            .append_basic_block(function, labels::WHILE_COND);
        let body_bb = self
            .context
            .append_basic_block(function, labels::WHILE_BODY);
        let exit_bb = self
            .context
            .append_basic_block(function, labels::WHILE_EXIT);

        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BRANCH_UNCONDITIONAL))?;

        // Condition block
        self.builder.position_at_end(cond_bb);
        let cond = self.codegen_expression(condition)?;
        let cond_bool = cond.into_int_value();
        self.builder
            .build_conditional_branch(cond_bool, body_bb, exit_bb)
            .map_err(|_| llvm_err(error_messages::ERR_WHILE_COND_BRANCH))?;

        // Body block with break/continue context
        self.builder.position_at_end(body_bb);
        self.loop_context.push(LoopContext {
            continue_block: cond_bb,
            break_block: exit_bb,
        });

        self.codegen_statements(&body.statements)?;

        self.loop_context.pop();

        self.ensure_block_branches_to(cond_bb)?;
        self.builder.position_at_end(exit_bb);
        Ok(())
    }
}
