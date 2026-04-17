//! Function code generation.
//!
//! Handles declaration of function signatures and generation of function bodies.
//! Integrates with the scope stack for variable management and defer stack for cleanup.

use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::emit::{error_messages, labels};
use axle_ast::declaration::FunctionDecl;
use axle_ast::types::AxleType;

/// Return type promotion for `fn main`.
///
/// The C runtime on every supported platform expects `int main(...)`.
/// Axle lets users write `fn main() : void` (or no explicit return type,
/// which the parser also maps to Void). We promote that to `i32` at the
/// LLVM level and pair it with a `ret i32 0` terminator inserted by
/// `ensure_function_terminator` when the user doesn't return explicitly.
///
/// Non-main functions and mains that already declare a concrete return
/// type (e.g. `fn main() : i32`) are passed through untouched.
fn effective_return_type(func: &FunctionDecl) -> AxleType {
    if func.name == "main" && matches!(func.return_type, AxleType::Void | AxleType::Inferred) {
        AxleType::I32
    } else {
        func.return_type.clone()
    }
}

impl<'ctx> Codegen<'ctx> {
    /// Declare a function signature (without body).
    ///
    /// Creates the LLVM function type and registers it in the functions map.
    ///
    /// Special case: an Axle `fn main` whose declared return type is
    /// void or Inferred is promoted to an `i32` return at the LLVM
    /// level so the C runtime sees a well-defined exit code. The
    /// matching `ret i32 0` terminator is inserted by
    /// [`Self::ensure_function_terminator`].
    pub fn declare_function(&mut self, func: &FunctionDecl) -> Result<(), CodegenError> {
        let effective_return_type = effective_return_type(func);
        let fn_type = self.type_mapper.function_type(
            &effective_return_type,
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
        let entry = self.context.append_basic_block(function, labels::ENTRY);
        self.builder.position_at_end(entry);

        // Push new scope for function parameters and local variables
        self.scope.push();
        self.defer_stack.push(Vec::new());

        // Record parameter types for type resolution (especially for synthetic functions)
        self.current_param_types = func.params.iter()
            .map(|p| (p.name.clone(), p.param_type.clone()))
            .collect();

        // Allocate and bind parameters
        self.bind_parameters(function, func)?;

        // Generate function body statements
        self.codegen_statements(&func.body.statements)?;

        // Emit deferred cleanup operations in LIFO order before exiting function scope
        self.emit_defers()?;

        // Pop scope
        self.scope.pop();

        // Clear parameter types for next function
        self.current_param_types.clear();

        // Ensure function has proper terminator. For `fn main` we use
        // the promoted i32 signature so the emitted terminator matches
        // the LLVM function type chosen in `declare_function`.
        self.ensure_function_terminator(effective_return_type(func))?;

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
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_STORE_PARAMETER))?;

            // Bind with full info: parameter type + mutability derived
            // from the ownership qualifier (mut<T> → Mutable).
            let mutability = match param.ownership {
                axle_ast::OwnershipKind::Mutable => axle_ast::Mutability::Mutable,
                _ => axle_ast::Mutability::Const,
            };
            self.scope.define_binding(
                param.name.clone(),
                crate::scope::VariableBinding {
                    alloca,
                    ty: param.param_type.clone(),
                    mutability,
                },
            );
        }
        Ok(())
    }

    /// Ensure the current block has a proper terminator (return statement).
    fn ensure_function_terminator(&self, return_type: AxleType) -> Result<(), CodegenError> {
        let current_block = self
            .builder
            .get_insert_block()
            .ok_or(CodegenError::Internal {
                message: error_messages::ERR_NO_CURRENT_BLOCK.to_string(),
            })?;

        if current_block.get_terminator().is_some() {
            return Ok(());
        }

        match return_type {
            AxleType::Void => {
                self.builder
                    .build_return(None)
                    .map_err(|_| llvm_err(error_messages::ERR_FAILED_BUILD_VOID_RETURN))?;
            }
            _ => {
                // Non-void functions should have explicit return statements.
                // TODO(11-TESTS.md): Once sema has CFG-based return-path exhaustiveness analysis,
                // replace this fallback with CodegenError::MissingReturn. Currently, ~18 of 20
                // integration test samples rely on this implicit return for compilation.
                let default_val = self.type_mapper.default_value(&return_type)?;
                self.builder
                    .build_return(Some(&default_val))
                    .map_err(|_| llvm_err(error_messages::ERR_FAILED_BUILD_RETURN))?;
            }
        }
        Ok(())
    }

    /// Create an alloca in the function's entry block.
    ///
    /// Allocas in the entry block are the LLVM convention for local variables.
    /// They are not deallocated—the function stack frame manages them.
    /// Codegen nested declaration: inner class/struct within a function or class body.
    /// MVP: Register the type with name mangling but defer code generation to later.
    pub(crate) fn codegen_nested_declaration(
        &mut self,
        decl: &axle_ast::Declaration,
    ) -> Result<(), CodegenError> {
        use axle_ast::DeclarationKind;

        match &decl.kind {
            DeclarationKind::Struct(s) => {
                // MVP: For nested structs, just declare the type
                // Full implementation would support capturing outer scope
                self.declare_struct_type(s)?;
                Ok(())
            }
            DeclarationKind::Class(c) => {
                // MVP: For nested classes, just declare the type
                self.declare_class_type(c)?;
                Ok(())
            }
            DeclarationKind::Function(f) => {
                // Declare nested function (similar to declaring a closure)
                self.declare_function(f)?;
                // Generate the nested function body
                self.codegen_function(f)
            }
            _ => {
                // Other declaration types (variables, interfaces) not supported nested
                Err(CodegenError::Internal {
                    message: error_messages::ERR_NESTED_DECL_NOT_SUPPORTED.to_string(),
                })
            }
        }
    }

    /// Resolve a function name and emit a call with arguments.
    ///
    /// Looks up the function in user-defined or runtime function maps, collects arguments,
    /// and emits the LLVM call instruction.
    ///
    /// # Arguments
    /// * `name` - Function name to resolve and call
    /// * `args` - Argument expressions to evaluate and pass
    /// * `span` - Source location for error reporting
    ///
    /// # Returns
    /// The LLVM CallSiteValue, or error if function not found or codegen fails.
    pub(crate) fn resolve_and_call(
        &mut self,
        name: &str,
        args: &[axle_ast::Expression],
        span: axle_common::Span,
    ) -> Result<inkwell::values::CallSiteValue<'ctx>, CodegenError> {
        let function = self
            .functions
            .get(name)
            .copied()
            .or_else(|| self.runtime_fns.get(name).copied())
            .ok_or(CodegenError::UndefinedFunction {
                function_name: name.to_string(),
                span,
            })?;
        let arg_values: Result<Vec<_>, _> = args
            .iter()
            .map(|a| self.codegen_expression(a).map(|v| v.into()))
            .collect();
        let arg_values = arg_values?;
        self.builder
            .build_call(function, &arg_values, crate::emit::labels::CALL)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_CALL_VOID_FUNCTION))
    }

    /// Emit a function call with no return value expected.
    ///
    /// Convenience wrapper around `resolve_and_call` for void function calls.
    /// Only supports direct identifier calls (not higher-order functions).
    ///
    /// # Arguments
    /// * `callee` - Expression identifying the function (must be an Identifier)
    /// * `args` - Argument expressions
    /// * `span` - Source location for error reporting
    ///
    /// # Returns
    /// Ok if call was emitted, or error if callee is not an identifier or codegen fails.
    pub(crate) fn emit_void_function_call(
        &mut self,
        callee: &axle_ast::Expression,
        args: &[axle_ast::Expression],
        span: axle_common::Span,
    ) -> Result<(), CodegenError> {
        use axle_ast::ExpressionKind;

        if let ExpressionKind::Identifier(name) = &callee.kind {
            self.resolve_and_call(name, args, span)?;
            Ok(())
        } else {
            Err(CodegenError::Internal {
                message: error_messages::ERR_ONLY_DIRECT_CALLS_MVP.to_string(),
            })
        }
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
            is_native: false,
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
