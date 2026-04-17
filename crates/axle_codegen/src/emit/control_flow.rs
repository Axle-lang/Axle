//! Control flow code generation.
//!
//! Handles if/else statements, return, break, continue, blocks, and nested declarations.

use crate::codegen::Codegen;
use crate::error::{internal_err, llvm_err, CodegenError};
use crate::emit::error_messages;
use crate::emit::labels;
use axle_ast::Statement;

impl<'ctx> Codegen<'ctx> {
    /// Generate code for a return statement.
    pub(crate) fn codegen_return(
        &mut self,
        expr: &Option<axle_ast::Expression>,
    ) -> Result<(), CodegenError> {
        self.emit_defers()?;
        if let Some(e) = expr {
            let val = self.codegen_expression(e)?;
            self.builder
                .build_return(Some(&val))
                .map_err(|_| llvm_err(error_messages::ERR_BUILD_RETURN_VALUE))?;
        } else {
            self.builder
                .build_return(None)
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_BUILD_VOID_RETURN))?;
        }
        Ok(())
    }

    /// Codegen for if-else statements with optional else-if chain.
    pub(crate) fn codegen_if_statement(
        &mut self,
        condition: &axle_ast::Expression,
        then_block: &axle_ast::Block,
        else_block: &Option<axle_ast::Block>,
        else_if: &Option<Box<Statement>>,
    ) -> Result<(), CodegenError> {
        let cond = self.codegen_expression(condition)?;
        let cond_bool = cond.into_int_value();

        let function = self.require_current_function(error_messages::ERR_IF_OUTSIDE_FUNCTION)?;

        let then_bb = self.context.append_basic_block(function, labels::THEN_BB);
        let else_bb = self.context.append_basic_block(function, labels::ELSE_BB);
        let merge_bb = self.context.append_basic_block(function, labels::MERGE_BB);

        self.builder
            .build_conditional_branch(cond_bool, then_bb, else_bb)
            .map_err(|_| llvm_err(error_messages::ERR_EMIT_COND_BRANCH))?;

        // Then block
        self.builder.position_at_end(then_bb);
        self.codegen_statements(&then_block.statements)?;
        self.ensure_block_branches_to(merge_bb)?;

        // Else block
        self.builder.position_at_end(else_bb);
        if let Some(else_blk) = else_block {
            self.codegen_statements(&else_blk.statements)?;
        } else if let Some(else_if_stmt) = else_if {
            self.codegen_statement(else_if_stmt)?;
        }
        self.ensure_block_branches_to(merge_bb)?;

        self.builder.position_at_end(merge_bb);
        Ok(())
    }

    /// Codegen for nested blocks with scope management.
    pub(crate) fn codegen_block(&mut self, block: &axle_ast::Block) -> Result<(), CodegenError> {
        self.scope.push();
        self.defer_stack.push(Vec::new());

        self.codegen_statements(&block.statements)?;

        self.emit_defers()?;
        self.scope.pop();

        Ok(())
    }

    /// Codegen for break statements.
    pub(crate) fn codegen_break(&mut self) -> Result<(), CodegenError> {
        let break_target = self
            .loop_context
            .last()
            .ok_or(internal_err(error_messages::ERR_BREAK_OUTSIDE_LOOP))?
            .break_block;

        self.emit_defers()?;
        self.builder
            .build_unconditional_branch(break_target)
            .map_err(|_| llvm_err(error_messages::ERR_EMIT_BREAK_BRANCH))?;

        Ok(())
    }

    /// Codegen for continue statements.
    pub(crate) fn codegen_continue(&mut self) -> Result<(), CodegenError> {
        let continue_target = self
            .loop_context
            .last()
            .ok_or(internal_err(error_messages::ERR_CONTINUE_OUTSIDE_LOOP))?
            .continue_block;

        self.emit_defers()?;
        self.builder
            .build_unconditional_branch(continue_target)
            .map_err(|_| llvm_err(error_messages::ERR_EMIT_CONTINUE_BRANCH))?;

        Ok(())
    }

    /// Ensure a block has a terminator, branching to target if needed.
    ///
    /// If the current insert block has no terminator, emit an unconditional
    /// branch to the target block. This is a common cleanup pattern after
    /// generating code that doesn't explicitly branch.
    ///
    /// # Arguments
    /// * `target_bb` - The block to branch to if needed
    ///
    /// # Returns
    /// - `Ok(())` if the block already has a terminator or branch was emitted
    /// - `Err` if retrieving the current block fails or branch emission fails
    pub(crate) fn ensure_block_branches_to(
        &self,
        target_bb: inkwell::basic_block::BasicBlock<'ctx>,
    ) -> Result<(), CodegenError> {
        let current_block = self
            .builder
            .get_insert_block()
            .ok_or(internal_err(error_messages::ERR_NO_INSERT_BLOCK))?;

        if current_block.get_terminator().is_none() {
            self.builder
                .build_unconditional_branch(target_bb)
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_EMIT_BRANCH_TARGET))?;
        }
        Ok(())
    }
}
