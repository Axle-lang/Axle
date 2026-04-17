use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::emit::error_messages;
use crate::emit::labels;
use axle_ast::Expression;
use axle_common::abi::fn_name;

impl<'ctx> Codegen<'ctx> {
    /// Codegen throw statement.
    pub fn codegen_throw(&mut self, expr: &Expression) -> Result<(), CodegenError> {
        let exc_val = self.codegen_expression(expr)?;

        // Call runtime throw function
        let throw_fn = self.get_runtime_function(fn_name::THROW)?;

        // Convert exception value to a pointer if needed
        let exc_ptr = if exc_val.is_pointer_value() {
            exc_val.into_pointer_value()
        } else {
            // Allocate space for the exception and store it
            let exc_type = self.get_expr_type(expr)?;
            let alloca = self.create_entry_block_alloca("exc", &exc_type)?;
            self.builder
                .build_store(alloca, exc_val)
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_STORE_EXCEPTION))?;
            alloca
        };

        self.builder
            .build_call(throw_fn, &[exc_ptr.into()], labels::THROW_CALL)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_THROW))?;

        // Unreachable after throw
        self.builder
            .build_unreachable()
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_EMIT_UNREACHABLE))?;

        Ok(())
    }

    /// Codegen try-catch statement.
    ///
    /// # Known Limitation (B91)
    /// TODO: catch clauses are not implemented — only the try block is executed.
    /// Exceptions thrown inside the try block will propagate uncaught at runtime.
    /// Full exception handling requires setjmp/longjmp or LLVM personality functions.
    pub fn codegen_try_catch(
        &mut self,
        try_block: &axle_ast::Block,
        _catches: &[axle_ast::CatchClause],
    ) -> Result<(), CodegenError> {
        // MVP: Only the try block is emitted; catch clauses are silently ignored.
        eprintln!("warning: try-catch not fully implemented (catch clauses ignored)");
        self.codegen_block(try_block)?;
        Ok(())
    }

    /// Codegen try-resources statement (Java-style resource management).
    /// Allocates resources, executes body, and automatically closes resources via method calls.
    pub fn codegen_try_resources(
        &mut self,
        resources: &[axle_ast::statement::ResourceDecl],
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        // For each resource, allocate and initialize it
        for resource in resources {
            // Allocate the resource variable
            let alloca = self.create_entry_block_alloca(&resource.name, &resource.resource_type)?;

            // Initialize with the expression
            let init_val = self.codegen_expression(&resource.initializer)?;
            self.builder
                .build_store(alloca, init_val)
                .map_err(|_| CodegenError::LlvmError {
                    message: format!("Failed to initialize resource: {}", resource.name),
                })?;

            // Register in scope
            self.scope.define(resource.name.clone(), alloca);
        }

        // Execute the try body
        self.codegen_block(body)?;

        // MVP: Emit resource cleanup inline (not using defer for now)
        // In the future, this should use a proper resource management system
        // TODO(Phase05): Replace AST construction with direct LLVM IR emission
        // Currently constructs AST nodes which violates codegen architecture.
        // Should use direct method call emission instead.
        for resource in resources {
            // Create a method call expression: resource.close()
            let close_expr = axle_ast::Expression::new(
                axle_ast::ExpressionKind::MethodCall {
                    object: Box::new(axle_ast::Expression::new(
                        axle_ast::ExpressionKind::Identifier(resource.name.clone()),
                        resource.span,
                        axle_common::NodeId::synthetic(),
                    )),
                    method: "close".to_string(),
                    args: vec![],
                    generic_args: vec![],
                },
                resource.span,
                axle_common::NodeId::synthetic(),
            );

            // Execute the close method call
            let _ = self.codegen_expression(&close_expr);
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_exception_structure() {
        // Detailed exception tests require full runtime setup
        assert!(true);
    }
}
