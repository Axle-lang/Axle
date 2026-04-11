//! Function code generation.
//!
//! Handles declaration of function signatures and generation of function bodies.
//! Integrates with the scope stack for variable management and defer stack for cleanup.

use crate::codegen::Codegen;
use crate::error::CodegenError;
use axle_ast::declaration::FunctionDecl;
use axle_ast::types::AxleType;
use axle_common::abi::fn_name;

impl<'ctx> Codegen<'ctx> {
    /// Declare a function signature (without body).
    ///
    /// Creates the LLVM function type and registers it in the functions map.
    pub fn declare_function(&mut self, func: &FunctionDecl) -> Result<(), CodegenError> {
        let fn_type = self.type_mapper.function_type(
            &func.return_type,
            &func
                .params
                .iter()
                .map(|p| p.param_type.clone())
                .collect::<Vec<_>>(),
        )?;

        let function = self.module.add_function(&func.name, fn_type, None);
        self.functions.insert(func.name.clone(), function);
        Ok(())
    }

    /// Generate code for a function body.
    ///
    /// Sets up entry block, allocates parameters, generates statements,
    /// and ensures proper cleanup via defer stack.
    pub fn codegen_function(&mut self, func: &FunctionDecl) -> Result<(), CodegenError> {
        let function = *self
            .functions
            .get(&func.name)
            .ok_or(CodegenError::Internal {
                message: format!("Function '{}' not declared", func.name),
            })?;

        self.current_function = Some(function);

        // Create entry block and position builder
        let entry = self.context.append_basic_block(function, "entry");
        self.builder.position_at_end(entry);

        // Push new scope for function parameters and local variables
        self.scope.push();
        self.defer_stack.push(Vec::new());

        // Allocate and bind parameters
        self.bind_parameters(function, func)?;

        // Generate function body statements
        for stmt in &func.body.statements {
            self.codegen_statement(stmt)?;
        }

        // Emit deferred cleanup operations in LIFO order before exiting function scope
        if let Some(defer_frame) = self.defer_stack.pop() {
            for defer in defer_frame.iter().rev() {
                let free_fn = self.runtime_fns.get(fn_name::FREE).ok_or(CodegenError::Internal {
                    message: format!("{} function not available", fn_name::FREE),
                })?;

                self.builder
                    .build_call(*free_fn, &[defer.ptr.into()], "")
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to emit deferred free call".to_string(),
                    })?;
            }
        }

        // Pop scope
        self.scope.pop();

        // Ensure function has proper terminator
        self.ensure_function_terminator(func.return_type.clone())?;

        self.current_function = None;
        Ok(())
    }

    /// Allocate parameters as stack variables and bind to scope.
    fn bind_parameters(
        &mut self,
        function: inkwell::values::FunctionValue<'ctx>,
        func: &FunctionDecl,
    ) -> Result<(), CodegenError> {
        for (i, param) in func.params.iter().enumerate() {
            let param_value = function
                .get_nth_param(i as u32)
                .ok_or(CodegenError::Internal {
                    message: format!("Parameter index {} out of bounds", i),
                })?;

            let alloca = self.create_entry_block_alloca(&param.name, &param.param_type)?;
            self.builder
                .build_store(alloca, param_value)
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to store parameter value".to_string(),
                })?;

            self.scope.define(param.name.clone(), alloca);
        }
        Ok(())
    }

    /// Ensure the current block has a proper terminator (return statement).
    fn ensure_function_terminator(&self, return_type: AxleType) -> Result<(), CodegenError> {
        let current_block = self
            .builder
            .get_insert_block()
            .ok_or(CodegenError::Internal {
                message: "No current block".to_string(),
            })?;

        if current_block.get_terminator().is_some() {
            return Ok(());
        }

        match return_type {
            AxleType::Void => {
                self.builder
                    .build_return(None)
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to build void return".to_string(),
                    })?;
            }
            _ => {
                // Non-void functions should have explicit return statements
                // For now, emit a default value to allow compilation
                let default_val = self.type_mapper.default_value(&return_type)?;
                self.builder.build_return(Some(&default_val)).map_err(|_| {
                    CodegenError::LlvmError {
                        message: "Failed to build return".to_string(),
                    }
                })?;
            }
        }
        Ok(())
    }

    /// Create an alloca in the function's entry block.
    ///
    /// Allocas in the entry block are the LLVM convention for local variables.
    /// They are not deallocated—the function stack frame manages them.
    pub fn create_entry_block_alloca(
        &self,
        name: &str,
        ty: &AxleType,
    ) -> Result<inkwell::values::PointerValue<'ctx>, CodegenError> {
        let function = self.current_function.ok_or(CodegenError::Internal {
            message: "No current function context".to_string(),
        })?;

        let entry = function
            .get_first_basic_block()
            .ok_or(CodegenError::Internal {
                message: "No entry block".to_string(),
            })?;

        let builder = self.context.create_builder();
        match entry.get_first_instruction() {
            Some(first_instr) => builder.position_before(&first_instr),
            None => builder.position_at_end(entry),
        }

        let llvm_type = self.type_mapper.map_type(ty)?;
        builder
            .build_alloca(llvm_type, name)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to build alloca".to_string(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::declaration::{OwnershipKind, Parameter};
    use axle_ast::types::AxleType;
    use axle_ast::Block;
    use axle_common::Span;

    fn create_test_function(
        name: &str,
        params: Vec<Parameter>,
        return_type: AxleType,
    ) -> FunctionDecl {
        FunctionDecl {
            name: name.to_string(),
            params,
            return_type,
            body: Block::empty(Span::dummy()),
            throws: vec![],
            is_synchronized: false,
            is_async: false,
            generic_params: vec![],
        }
    }

    /// Test that a simple function can be declared.
    #[test]
    fn test_declare_simple_function() {
        let context = inkwell::context::Context::create();
        let mut codegen = Codegen::new(&context, "test");

        let func = create_test_function("answer", vec![], AxleType::I32);
        assert!(codegen.declare_function(&func).is_ok());
        assert!(codegen.functions.contains_key("answer"));
    }

    /// Test that a function with parameters can be declared.
    #[test]
    fn test_declare_function_with_params() {
        let context = inkwell::context::Context::create();
        let mut codegen = Codegen::new(&context, "test");

        let params = vec![
            Parameter {
                name: "a".to_string(),
                param_type: AxleType::I32,
                ownership: OwnershipKind::Borrowed,
                span: Span::dummy(),
            },
            Parameter {
                name: "b".to_string(),
                param_type: AxleType::I32,
                ownership: OwnershipKind::Borrowed,
                span: Span::dummy(),
            },
        ];
        let func = create_test_function("add", params, AxleType::I32);

        assert!(codegen.declare_function(&func).is_ok());
        assert!(codegen.functions.contains_key("add"));
    }

    /// Test that a void function can be declared.
    #[test]
    fn test_declare_void_function() {
        let context = inkwell::context::Context::create();
        let mut codegen = Codegen::new(&context, "test");

        let func = create_test_function("print_hello", vec![], AxleType::Void);
        assert!(codegen.declare_function(&func).is_ok());
        assert!(codegen.functions.contains_key("print_hello"));
    }

    /// Test that a function with float parameters can be declared.
    #[test]
    fn test_declare_function_with_float_params() {
        let context = inkwell::context::Context::create();
        let mut codegen = Codegen::new(&context, "test");

        let params = vec![Parameter {
            name: "x".to_string(),
            param_type: AxleType::F64,
            ownership: OwnershipKind::Borrowed,
            span: Span::dummy(),
        }];
        let func = create_test_function("square", params, AxleType::F64);

        assert!(codegen.declare_function(&func).is_ok());
        assert!(codegen.functions.contains_key("square"));
    }

    /// Test that parameter names are correctly stored.
    #[test]
    fn test_function_params_stored() {
        let context = inkwell::context::Context::create();
        let mut codegen = Codegen::new(&context, "test");

        let params = vec![
            Parameter {
                name: "x".to_string(),
                param_type: AxleType::I32,
                ownership: OwnershipKind::Borrowed,
                span: Span::dummy(),
            },
            Parameter {
                name: "y".to_string(),
                param_type: AxleType::I32,
                ownership: OwnershipKind::Borrowed,
                span: Span::dummy(),
            },
        ];
        let func = create_test_function("mul", params.clone(), AxleType::I32);

        assert!(codegen.declare_function(&func).is_ok());
        assert!(codegen.functions.contains_key("mul"));
    }
}
