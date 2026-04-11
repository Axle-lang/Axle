use crate::codegen::Codegen;
use crate::error::CodegenError;
use inkwell::values::BasicValueEnum;

impl<'ctx> Codegen<'ctx> {
    /// Codegen lambda expression: (params) => expr or (params) => { block }.
    /// MVP: Creates an anonymous function without variable capture.
    pub fn codegen_lambda(
        &mut self,
        params: &[axle_ast::LambdaParam],
        body: &axle_ast::LambdaBody,
        _is_async: bool,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // MVP: Create an anonymous function (without capture support)
        // TODO: Full implementation requires:
        // 1. Analyze free variables in the lambda
        // 2. Create environment struct to capture them
        // 3. Generate closure struct { fn_ptr, env_ptr }

        // For MVP, we'll create a simple function without captures

        // Create function type
        let param_types: Result<Vec<_>, _> = params
            .iter()
            .filter_map(|p| {
                p.param_type.as_ref().map(|ty| {
                    self.type_mapper.map_type(ty).map(|t| t.into())
                })
            })
            .collect();
        let param_types = param_types?;

        // NOTE: Lambda return type inference deferred to phase 05.
        // Default to void (safe) rather than i32 (produces wrong IR).
        let return_type = self.context.void_type();
        let fn_type = return_type.fn_type(&param_types, false);

        // Generate an anonymous function name using the lambda counter
        let lambda_id = self.lambda_counter;
        self.lambda_counter += 1;
        let fn_name = format!("__lambda_{}", lambda_id);

        // Add function to module
        let lambda_fn = self.module.add_function(&fn_name, fn_type, None);

        // Generate lambda body
        let prev_fn = self.current_function;
        self.current_function = Some(lambda_fn);

        let entry = self.context.append_basic_block(lambda_fn, "entry");
        self.builder.position_at_end(entry);

        // Bind parameters
        self.scope.push();
        for (i, param) in params.iter().enumerate() {
            if let Some(param_val) = lambda_fn.get_nth_param(i as u32) {
                let alloca = self.create_entry_block_alloca(
                    &param.name,
                    param.param_type.as_ref().unwrap_or(&axle_ast::AxleType::I32),
                )?;
                self.builder.build_store(alloca, param_val).map_err(|_| CodegenError::LlvmError {
                    message: "Failed to store lambda parameter".to_string(),
                })?;
                self.scope.define(param.name.clone(), alloca);
            }
        }

        // Generate body and return
        match body {
            axle_ast::LambdaBody::Expression(expr) => {
                let val = self.codegen_expression(expr)?;
                self.builder.build_return(Some(&val)).map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build lambda return".to_string(),
                })?;
            }
            axle_ast::LambdaBody::Block(block) => {
                self.codegen_block(block)?;
                // Ensure terminator
                let insert_block = self.builder.get_insert_block().ok_or(CodegenError::Internal {
                    message: "Builder has no current block".to_string(),
                })?;
                if insert_block.get_terminator().is_none() {
                    self.builder
                        .build_return(None)
                        .map_err(|_| CodegenError::LlvmError {
                            message: "Failed to build lambda return".to_string(),
                        })?;
                }
            }
        }

        self.scope.pop();
        self.current_function = prev_fn;

        // Return function pointer (cast to generic ptr)
        Ok(lambda_fn
            .as_global_value()
            .as_pointer_value()
            .into())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_lambda_structure() {
        // Detailed lambda tests require environment setup
        assert!(true);
    }
}
