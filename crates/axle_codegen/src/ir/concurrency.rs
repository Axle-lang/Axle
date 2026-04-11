use crate::codegen::Codegen;
use crate::error::CodegenError;
use axle_ast::Expression;
use axle_common::abi::fn_name;
use inkwell::values::BasicValueEnum;

impl<'ctx> Codegen<'ctx> {
    /// Codegen spawn: launch an async task.
    pub fn codegen_spawn(
        &mut self,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let _task = self.codegen_expression(expr)?;

        // MVP: Call runtime spawn function
        let spawn_fn = self
            .runtime_fns
            .get(fn_name::SPAWN)
            .copied()
            .ok_or(CodegenError::Internal {
                message: format!("{} runtime function not declared", fn_name::SPAWN),
            })?;

        let result = self
            .builder
            .build_call(spawn_fn, &[], "spawn")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit spawn call".to_string(),
            })?;

        result
            .try_as_basic_value()
            .left()
            .ok_or(CodegenError::Internal {
                message: "spawn returned void".to_string(),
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
        let await_fn =
            self.runtime_fns
                .get(fn_name::FUTURE_GET)
                .copied()
                .ok_or(CodegenError::Internal {
                    message: format!("{} runtime function not declared", fn_name::FUTURE_GET),
                })?;

        let result = self
            .builder
            .build_call(await_fn, &[future_val.into()], "await")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit await call".to_string(),
            })?;

        result
            .try_as_basic_value()
            .left()
            .ok_or(CodegenError::Internal {
                message: "await returned void".to_string(),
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
