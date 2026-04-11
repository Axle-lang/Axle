//! Control flow code generation.
//!
//! Handles if/else statements, return, break, continue, blocks, and nested declarations.

use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::ir::labels;
use crate::ir::error_messages;
use axle_ast::Statement;

impl<'ctx> Codegen<'ctx> {
    /// Generate code for a return statement.
    pub(crate) fn codegen_return(
        &mut self,
        expr: &Option<axle_ast::Expression>,
    ) -> Result<(), CodegenError> {
        if let Some(e) = expr {
            let val = self.codegen_expression(e)?;
            self.builder
                .build_return(Some(&val))
                .map_err(|_| llvm_err("Failed to build return with value"))?;
        } else {
            self.builder
                .build_return(None)
                .map_err(|_| llvm_err("Failed to build void return"))?;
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

        let function = self.current_function.ok_or(CodegenError::Internal {
            message: error_messages::ERR_IF_OUTSIDE_FUNCTION.to_string(),
        })?;

        let then_bb = self.context.append_basic_block(function, labels::THEN_BB);
        let else_bb = self.context.append_basic_block(function, labels::ELSE_BB);
        let merge_bb = self.context.append_basic_block(function, labels::MERGE_BB);

        self.builder
            .build_conditional_branch(cond_bool, then_bb, else_bb)
            .map_err(|_| llvm_err("Failed to emit conditional branch"))?;

        // Then block
        self.builder.position_at_end(then_bb);
        for s in &then_block.statements {
            self.codegen_statement(s)?;
        }
        self.ensure_block_branches_to(merge_bb)?;

        // Else block
        self.builder.position_at_end(else_bb);
        if let Some(else_blk) = else_block {
            for s in &else_blk.statements {
                self.codegen_statement(s)?;
            }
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

        for s in &block.statements {
            self.codegen_statement(s)?;
        }

        self.emit_defers()?;
        self.scope.pop();

        Ok(())
    }

    /// Codegen for break statements.
    pub(crate) fn codegen_break(&mut self) -> Result<(), CodegenError> {
        let break_target = self
            .loop_context
            .last()
            .ok_or(CodegenError::Internal {
                message: error_messages::ERR_BREAK_OUTSIDE_LOOP.to_string(),
            })?
            .break_block;

        self.builder
            .build_unconditional_branch(break_target)
            .map_err(|_| llvm_err("Failed to emit break branch"))?;

        Ok(())
    }

    /// Codegen for continue statements.
    pub(crate) fn codegen_continue(&mut self) -> Result<(), CodegenError> {
        let continue_target = self
            .loop_context
            .last()
            .ok_or(CodegenError::Internal {
                message: error_messages::ERR_CONTINUE_OUTSIDE_LOOP.to_string(),
            })?
            .continue_block;

        self.builder
            .build_unconditional_branch(continue_target)
            .map_err(|_| llvm_err("Failed to emit continue branch"))?;

        Ok(())
    }
}
