//! Statement code generation.

use crate::codegen::Codegen;
use crate::error::CodegenError;
use axle_ast::{Statement, StatementKind};

impl<'ctx> Codegen<'ctx> {
    /// Generate LLVM code for a statement.
    pub fn codegen_statement(&mut self, stmt: &Statement) -> Result<(), CodegenError> {
        match &stmt.kind {
            StatementKind::VariableDecl(v) => {
                self.codegen_variable_decl(v, stmt)?;
                Ok(())
            }

            StatementKind::Expression(expr) => {
                self.codegen_expression(expr)?;
                Ok(())
            }

            StatementKind::Return(expr) => {
                if let Some(e) = expr {
                    let val = self.codegen_expression(e)?;
                    self.builder.build_return(Some(&val)).map_err(|_| {
                        CodegenError::LlvmError {
                            message: "Failed to build return".to_string(),
                        }
                    })?;
                } else {
                    self.builder.build_return(None).map_err(|_| {
                        CodegenError::LlvmError {
                            message: "Failed to build return".to_string(),
                        }
                    })?;
                }
                Ok(())
            }

            StatementKind::If {
                condition,
                then_block,
                else_block,
                else_if,
            } => {
                self.codegen_if_statement(condition, then_block, else_block, else_if, stmt)
            }

            StatementKind::While { condition, body } => {
                self.codegen_while_loop(condition, body, stmt)
            }

            StatementKind::ForLoop {
                initializer,
                condition,
                update,
                body,
            } => {
                self.codegen_for_loop(initializer, condition, update, body, stmt)
            }

            StatementKind::Block(block) => {
                for stmt in &block.statements {
                    self.codegen_statement(stmt)?;
                }
                Ok(())
            }

            StatementKind::Free(expr) => {
                let ptr = self.codegen_expression(expr)?;
                let free_fn = self.runtime_functions.get("free").copied().ok_or(
                    CodegenError::FunctionNotFound {
                        name: "free".to_string(),
                        span: stmt.span,
                    },
                )?;
                self.builder.build_call(free_fn, &[ptr.into()], "").map_err(|_| {
                    CodegenError::LlvmError {
                        message: "Failed to call free".to_string(),
                    }
                })?;
                Ok(())
            }

            StatementKind::Defer(_) => {
                // Defer is handled at the safety analysis level
                // Here we just skip it (would need stack tracking for runtime defers)
                Ok(())
            }

            _ => Err(CodegenError::Internal {
                message: format!("Unimplemented statement type: {:?}", stmt.kind),
            }),
        }
    }

    fn codegen_variable_decl(
        &mut self,
        var: &axle_ast::declaration::VariableDecl,
        stmt: &Statement,
    ) -> Result<(), CodegenError> {
        let var_type = var
            .var_type
            .as_ref()
            .ok_or(CodegenError::Internal {
                message: "Variable without type".to_string(),
            })?;

        let alloca = self.create_entry_block_alloca(&var.name, var_type)?;

        if let Some(init) = &var.initializer {
            let value = self.codegen_expression(init)?;
            self.builder.build_store(alloca, value).map_err(|_| {
                CodegenError::LlvmError {
                    message: "Failed to store initial value".to_string(),
                }
            })?;
        }

        self.variables.insert(var.name.clone(), alloca);
        Ok(())
    }

    fn codegen_if_statement(
        &mut self,
        condition: &axle_ast::Expression,
        then_block: &axle_ast::Block,
        else_block: &Option<Box<axle_ast::Block>>,
        else_if: &Option<Box<axle_ast::Statement>>,
        stmt: &Statement,
    ) -> Result<(), CodegenError> {
        let cond = self.codegen_expression(condition)?;
        let cond_bool = cond.into_int_value();

        let function = self.current_function.ok_or(CodegenError::Internal {
            message: "If statement outside function".to_string(),
        })?;

        let then_bb = self.context.append_basic_block(function, "then");
        let else_bb = self.context.append_basic_block(function, "else");
        let merge_bb = self.context.append_basic_block(function, "merge");

        self.builder.build_conditional_branch(cond_bool, then_bb, else_bb).map_err(|_| {
            CodegenError::LlvmError {
                message: "Failed to build conditional branch".to_string(),
            }
        })?;

        // Then block
        self.builder.position_at_end(then_bb);
        for s in &then_block.statements {
            self.codegen_statement(s)?;
        }
        let then_terminator = self.builder.get_insert_block().unwrap().get_terminator();
        if then_terminator.is_none() {
            self.builder.build_unconditional_branch(merge_bb).map_err(|_| {
                CodegenError::LlvmError {
                    message: "Failed to build branch".to_string(),
                }
            })?;
        }

        // Else block
        self.builder.position_at_end(else_bb);
        if let Some(else_blk) = else_block {
            for s in &else_blk.statements {
                self.codegen_statement(s)?;
            }
        } else if let Some(else_if_stmt) = else_if {
            self.codegen_statement(else_if_stmt)?;
        }
        let else_terminator = self.builder.get_insert_block().unwrap().get_terminator();
        if else_terminator.is_none() {
            self.builder.build_unconditional_branch(merge_bb).map_err(|_| {
                CodegenError::LlvmError {
                    message: "Failed to build branch".to_string(),
                }
            })?;
        }

        self.builder.position_at_end(merge_bb);
        Ok(())
    }

    fn codegen_while_loop(
        &mut self,
        condition: &axle_ast::Expression,
        body: &axle_ast::Block,
        stmt: &Statement,
    ) -> Result<(), CodegenError> {
        let function = self.current_function.ok_or(CodegenError::Internal {
            message: "While loop outside function".to_string(),
        })?;

        let loop_bb = self.context.append_basic_block(function, "loop");
        let body_bb = self.context.append_basic_block(function, "body");
        let exit_bb = self.context.append_basic_block(function, "exit");

        self.builder.build_unconditional_branch(loop_bb).map_err(|_| {
            CodegenError::LlvmError {
                message: "Failed to build branch".to_string(),
            }
        })?;

        // Loop condition
        self.builder.position_at_end(loop_bb);
        let cond = self.codegen_expression(condition)?;
        let cond_bool = cond.into_int_value();
        self.builder.build_conditional_branch(cond_bool, body_bb, exit_bb).map_err(|_| {
            CodegenError::LlvmError {
                message: "Failed to build conditional branch".to_string(),
            }
        })?;

        // Loop body
        self.builder.position_at_end(body_bb);
        for s in &body.statements {
            self.codegen_statement(s)?;
        }
        self.builder.build_unconditional_branch(loop_bb).map_err(|_| {
            CodegenError::LlvmError {
                message: "Failed to build branch".to_string(),
            }
        })?;

        self.builder.position_at_end(exit_bb);
        Ok(())
    }

    fn codegen_for_loop(
        &mut self,
        initializer: &Option<Box<axle_ast::Statement>>,
        condition: &Option<Box<axle_ast::Expression>>,
        update: &Option<Box<axle_ast::Statement>>,
        body: &axle_ast::Block,
        stmt: &Statement,
    ) -> Result<(), CodegenError> {
        // Initialize
        if let Some(init) = initializer {
            self.codegen_statement(init)?;
        }

        let function = self.current_function.ok_or(CodegenError::Internal {
            message: "For loop outside function".to_string(),
        })?;

        let loop_bb = self.context.append_basic_block(function, "loop");
        let body_bb = self.context.append_basic_block(function, "body");
        let update_bb = self.context.append_basic_block(function, "update");
        let exit_bb = self.context.append_basic_block(function, "exit");

        self.builder.build_unconditional_branch(loop_bb).map_err(|_| {
            CodegenError::LlvmError {
                message: "Failed to build branch".to_string(),
            }
        })?;

        // Loop condition
        self.builder.position_at_end(loop_bb);
        if let Some(cond) = condition {
            let cond_val = self.codegen_expression(cond)?;
            let cond_bool = cond_val.into_int_value();
            self.builder.build_conditional_branch(cond_bool, body_bb, exit_bb).map_err(|_| {
                CodegenError::LlvmError {
                    message: "Failed to build conditional branch".to_string(),
                }
            })?;
        } else {
            self.builder.build_unconditional_branch(body_bb).map_err(|_| {
                CodegenError::LlvmError {
                    message: "Failed to build branch".to_string(),
                }
            })?;
        }

        // Loop body
        self.builder.position_at_end(body_bb);
        for s in &body.statements {
            self.codegen_statement(s)?;
        }
        self.builder.build_unconditional_branch(update_bb).map_err(|_| {
            CodegenError::LlvmError {
                message: "Failed to build branch".to_string(),
            }
        })?;

        // Update
        self.builder.position_at_end(update_bb);
        if let Some(upd) = update {
            self.codegen_statement(upd)?;
        }
        self.builder.build_unconditional_branch(loop_bb).map_err(|_| {
            CodegenError::LlvmError {
                message: "Failed to build branch".to_string(),
            }
        })?;

        self.builder.position_at_end(exit_bb);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
}
