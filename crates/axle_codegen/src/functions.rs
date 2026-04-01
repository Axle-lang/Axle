//! Function code generation.

use crate::codegen::Codegen;
use crate::error::CodegenError;
use axle_ast::declaration::FunctionDecl;

impl<'ctx> Codegen<'ctx> {
    /// Declare a function signature (without body).
    pub fn declare_function(&mut self, func: &FunctionDecl) -> Result<(), CodegenError> {
        let param_types: Result<Vec<_>, _> = func
            .params
            .iter()
            .map(|p| self.type_mapper.map_type(&p.param_type))
            .collect();
        let param_types = param_types?;

        let fn_type = self.type_mapper.function_type(&func.return_type, &func.params.iter().map(|p| p.param_type.clone()).collect::<Vec<_>>())?;

        let function = self.module.add_function(&func.name, fn_type, None);
        self.functions.insert(func.name.clone(), function);
        Ok(())
    }

    /// Generate code for a function body.
    pub fn codegen_function(&mut self, func: &FunctionDecl) -> Result<(), CodegenError> {
        let function = *self
            .functions
            .get(&func.name)
            .ok_or(CodegenError::FunctionNotFound {
                name: func.name.clone(),
                span: func.span,
            })?;

        self.current_function = Some(function);

        // Create entry block
        let entry = self.context.append_basic_block(function, "entry");
        self.builder.position_at_end(entry);

        // Save current variable scope
        let saved_vars = self.variables.clone();
        self.variables.clear();

        // Allocate parameters on the stack
        for (i, param) in func.params.iter().enumerate() {
            let param_value = function.get_nth_param(i as u32).ok_or(CodegenError::Internal {
                message: format!("Parameter {} not found", i),
            })?;

            let alloca = self.create_entry_block_alloca(&param.name, &param.param_type)?;
            self.builder.build_store(alloca, param_value).map_err(|_| {
                CodegenError::LlvmError {
                    message: "Failed to store parameter".to_string(),
                }
            })?;

            self.variables.insert(param.name.clone(), alloca);
        }

        // Generate function body
        for stmt in &func.body.statements {
            self.codegen_statement(stmt)?;
        }

        // If the function returns void and the last block has no terminator, add return
        if func.return_type == axle_ast::types::AxleType::Void {
            let current_block = self.builder.get_insert_block().ok_or(CodegenError::Internal {
                message: "No current block".to_string(),
            })?;
            if current_block.get_terminator().is_none() {
                self.builder.build_return(None).map_err(|_| {
                    CodegenError::LlvmError {
                        message: "Failed to build return".to_string(),
                    }
                })?;
            }
        }

        // Restore variable scope
        self.variables = saved_vars;
        self.current_function = None;

        Ok(())
    }

    /// Create an alloca in the function's entry block.
    /// This is the LLVM convention for local variables.
    pub fn create_entry_block_alloca(
        &self,
        name: &str,
        ty: &axle_ast::types::AxleType,
    ) -> Result<inkwell::values::PointerValue<'ctx>, CodegenError> {
        let function = self.current_function.ok_or(CodegenError::Internal {
            message: "No current function".to_string(),
        })?;

        let entry = function.get_first_basic_block().ok_or(CodegenError::Internal {
            message: "No entry block".to_string(),
        })?;

        let builder = self.context.create_builder();
        match entry.get_first_instruction() {
            Some(first_instr) => builder.position_before(&first_instr),
            None => builder.position_at_end(entry),
        }

        let llvm_type = self.type_mapper.map_type(ty)?;
        builder.build_alloca(llvm_type, name).map_err(|_| {
            CodegenError::LlvmError {
                message: "Failed to build alloca".to_string(),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Declaration, DeclarationKind, FunctionDecl, Block};
    use axle_ast::types::AxleType;
    use axle_ast::span::Span;

    #[test]
    fn test_declare_simple_function() {
        let context = inkwell::context::Context::create();
        let mut codegen = Codegen::new(&context, "test");

        let func = FunctionDecl {
            name: "test".to_string(),
            params: vec![],
            return_type: AxleType::I32,
            body: Block { statements: vec![] },
            span: Span::new(0, 1),
        };

        assert!(codegen.declare_function(&func).is_ok());
        assert!(codegen.functions.contains_key("test"));
    }

    #[test]
    fn test_declare_function_with_params() {
        let context = inkwell::context::Context::create();
        let mut codegen = Codegen::new(&context, "test");

        let func = FunctionDecl {
            name: "add".to_string(),
            params: vec![
                axle_ast::declaration::Parameter {
                    name: "a".to_string(),
                    param_type: AxleType::I32,
                    span: Span::new(0, 1),
                },
                axle_ast::declaration::Parameter {
                    name: "b".to_string(),
                    param_type: AxleType::I32,
                    span: Span::new(0, 1),
                },
            ],
            return_type: AxleType::I32,
            body: Block { statements: vec![] },
            span: Span::new(0, 1),
        };

        assert!(codegen.declare_function(&func).is_ok());
        assert!(codegen.functions.contains_key("add"));
    }
}
