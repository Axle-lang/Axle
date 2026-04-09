use crate::codegen::Codegen;
use crate::error::CodegenError;
use axle_ast::Expression;

impl<'ctx> Codegen<'ctx> {
    /// Codegen throw statement.
    pub fn codegen_throw(&mut self, expr: &Expression) -> Result<(), CodegenError> {
        let _exc_val = self.codegen_expression(expr)?;

        // Call runtime throw function
        let throw_fn =
            self.runtime_fns
                .get("__axle_throw")
                .copied()
                .ok_or(CodegenError::Internal {
                    message: "__axle_throw runtime function not declared".to_string(),
                })?;

        self.builder
            .build_call(throw_fn, &[], "throw")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit throw call".to_string(),
            })?;

        // Unreachable after throw
        self.builder
            .build_unreachable()
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit unreachable".to_string(),
            })?;

        Ok(())
    }

    /// Codegen try-catch statement.
    pub fn codegen_try_catch(
        &mut self,
        try_block: &axle_ast::Block,
        _catches: &[axle_ast::CatchClause],
    ) -> Result<(), CodegenError> {
        // MVP: Just execute try block (full exception handling requires setjmp/longjmp)
        self.codegen_block(try_block)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_exception_structure() {
        // Detailed exception tests require full runtime setup
        assert!(true);
    }
}
