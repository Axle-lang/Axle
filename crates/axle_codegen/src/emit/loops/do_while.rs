//! `do { body } while cond` codegen.

use crate::codegen::{Codegen, LoopContext};
use crate::error::{CodegenError, llvm_err};
use crate::emit::{error_messages, labels};

impl<'ctx> Codegen<'ctx> {
    pub fn codegen_do_while(
        &mut self,
        body: &axle_ast::Block,
        condition: &axle_ast::Expression,
    ) -> Result<(), CodegenError> {
        let function = self.current_function.ok_or(CodegenError::Internal {
            message: error_messages::ERR_DO_WHILE_OUTSIDE_FUNCTION.to_string(),
        })?;

        let body_bb = self
            .context
            .append_basic_block(function, labels::DO_WHILE_BODY);
        let cond_bb = self
            .context
            .append_basic_block(function, labels::DO_WHILE_COND);
        let exit_bb = self
            .context
            .append_basic_block(function, labels::DO_WHILE_EXIT);

        self.builder
            .build_unconditional_branch(body_bb)
            .map_err(|_| llvm_err("Failed to branch to do-while body"))?;

        // Body block with break/continue context
        self.builder.position_at_end(body_bb);
        self.loop_context.push(LoopContext {
            continue_block: cond_bb,
            break_block: exit_bb,
        });

        self.codegen_statements(&body.statements)?;

        self.loop_context.pop();

        self.ensure_block_branches_to(cond_bb)?;

        // Condition block
        self.builder.position_at_end(cond_bb);
        let cond = self.codegen_expression(condition)?;
        let cond_bool = cond.into_int_value();
        self.builder
            .build_conditional_branch(cond_bool, body_bb, exit_bb)
            .map_err(|_| llvm_err("Failed to emit do-while condition branch"))?;

        self.builder.position_at_end(exit_bb);
        Ok(())
    }
}
