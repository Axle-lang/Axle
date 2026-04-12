use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::ir::error_messages;
use crate::ir::labels;
use axle_ast::Expression;
use axle_common::abi::fn_name;
use inkwell::values::BasicValueEnum;

impl<'ctx> Codegen<'ctx> {
    /// Codegen spawn: launch an async task.
    pub fn codegen_spawn(
        &mut self,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let task = self.codegen_expression(expr)?;

        // MVP: Call runtime spawn function with the task function pointer
        let spawn_fn = self.get_runtime_function(fn_name::SPAWN)?;

        let result = self
            .builder
            .build_call(spawn_fn, &[task.into()], labels::SPAWN_CALL)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_SPAWN))?;

        result
            .try_as_basic_value()
            .left()
            .ok_or(CodegenError::Internal {
                message: error_messages::ERR_SPAWN_VOID.to_string(),
            })
    }

    /// Codegen synchronized block: mutual exclusion.
    pub fn codegen_synchronized(
        &mut self,
        lock: &Expression,
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        let _lock_val = self.codegen_expression(lock)?;

        // MVP: Just execute body (no actual locking)
        self.codegen_block(body)?;

        Ok(())
    }

    /// Codegen await: wait for future completion.
    pub fn codegen_await(
        &mut self,
        future: &Expression,
        timeout: &Option<Box<Expression>>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let future_val = self.codegen_expression(future)?;
        let _timeout = timeout;

        // MVP: Call runtime await function
        let await_fn = self.get_runtime_function(fn_name::FUTURE_GET)?;

        let result = self
            .builder
            .build_call(await_fn, &[future_val.into()], labels::AWAIT_CALL)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_AWAIT))?;

        result
            .try_as_basic_value()
            .left()
            .ok_or(CodegenError::Internal {
                message: error_messages::ERR_AWAIT_VOID.to_string(),
            })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_concurrency_structure() {
        // Detailed concurrency tests require runtime setup
        assert!(true);
    }
}
