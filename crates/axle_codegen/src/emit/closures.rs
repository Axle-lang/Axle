use crate::codegen::Codegen;
use crate::error::{internal_err, llvm_err, CodegenError};
use crate::emit::error_messages;
use crate::emit::labels;
use inkwell::types::BasicType;
use inkwell::values::BasicValueEnum;

impl<'ctx> Codegen<'ctx> {
    /// Codegen lambda expression: (params) => expr or (params) => { block }.
    /// MVP: Creates an anonymous function without variable capture.
    ///
    /// # TODO(closures): Full closure implementation
    ///
    /// Current limitation: No variable capture — closures cannot reference outer scope variables.
    ///
    /// Complete implementation steps:
    /// 1. **Free variable analysis**: Scan lambda body AST, identify variables not in lambda params
    /// 2. **Environment struct generation**: Create struct type {captured_var1: T1, ...} for each unique capture set
    /// 3. **Closure object creation**: Generate closure struct {fn_ptr: i8*, env_ptr: i8*} as the lambda value
    /// 4. **Call site handling**: When calling a closure, extract fn_ptr, pass env_ptr as hidden first parameter
    /// 5. **Async closure support**: For async lambdas, wrap in Future; coordinate with async/await codegen
    pub fn codegen_lambda(
        &mut self,
        params: &[axle_ast::LambdaParam],
        body: &axle_ast::LambdaBody,
        _is_async: bool,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // MVP: Create an anonymous function (without capture support)

        // For MVP, we'll create a simple function without captures

        // Create function type
        let param_types: Result<Vec<_>, _> = params
            .iter()
            .filter_map(|p| {
                p.param_type
                    .as_ref()
                    .map(|ty| self.type_mapper.map_type(ty).map(|t| t.into()))
            })
            .collect();
        let param_types = param_types?;

        // Infer return type from lambda body and create function type
        let fn_type = match body {
            axle_ast::LambdaBody::Expression(expr) => {
                // Expression body: infer return type from expression
                let expr_type = self.get_expr_type(expr)?;
                let return_type = self.type_mapper.map_type(&expr_type)?;
                return_type.fn_type(&param_types, false)
            }
            axle_ast::LambdaBody::Block(_) => {
                // Block body: void return type
                self.context.void_type().fn_type(&param_types, false)
            }
        };

        // Generate an anonymous function name using the lambda counter
        let lambda_id = self.lambda_counter;
        self.lambda_counter += 1;
        let fn_name = format!("{}{}", labels::LAMBDA_PREFIX, lambda_id);

        // Add function to module
        let lambda_fn = self.module.add_function(&fn_name, fn_type, None);

        // Generate lambda body
        let prev_fn = self.current_function;
        self.current_function = Some(lambda_fn);

        let entry = self.context.append_basic_block(lambda_fn, labels::ENTRY);
        self.builder.position_at_end(entry);

        // Bind parameters
        self.scope.push();
        for (i, param) in params.iter().enumerate() {
            if let Some(param_val) = lambda_fn.get_nth_param(i as u32) {
                let param_type = param.param_type.as_ref().ok_or(internal_err(format!(
                    "Lambda parameter '{}' has no type annotation",
                    param.name
                )))?;
                let alloca = self.create_entry_block_alloca(&param.name, param_type)?;
                self.builder
                    .build_store(alloca, param_val)
                    .map_err(|_| llvm_err(error_messages::ERR_FAILED_STORE_LAMBDA_PARAM))?;
                self.scope.define(param.name.clone(), alloca);
            }
        }

        // Generate body and return
        match body {
            axle_ast::LambdaBody::Expression(expr) => {
                let val = self.codegen_expression(expr)?;
                self.builder
                    .build_return(Some(&val))
                    .map_err(|_| llvm_err(error_messages::ERR_FAILED_BUILD_LAMBDA_RETURN))?;
            }
            axle_ast::LambdaBody::Block(block) => {
                self.codegen_block(block)?;
                // Ensure terminator
                let insert_block = self
                    .builder
                    .get_insert_block()
                    .ok_or(internal_err(error_messages::ERR_BUILDER_NO_CURRENT_BLOCK))?;
                if insert_block.get_terminator().is_none() {
                    self.builder
                        .build_return(None)
                        .map_err(|_| llvm_err(error_messages::ERR_FAILED_BUILD_LAMBDA_RETURN))?;
                }
            }
        }

        self.scope.pop();
        self.current_function = prev_fn;

        // Return function pointer (cast to generic ptr)
        Ok(lambda_fn.as_global_value().as_pointer_value().into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::NodeId;
    use inkwell::context::Context;

    #[test]
    fn test_lambda_creates_function_value() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        // Create a simple lambda parameter
        let param = axle_ast::LambdaParam {
            name: "x".to_string(),
            param_type: Some(axle_ast::AxleType::I32),
        };

        // Create a lambda body that returns the parameter
        let body_expr = axle_ast::Expression::with_type(
            axle_ast::ExpressionKind::Identifier("x".to_string()),
            axle_ast::Span::new(0, 1),
            axle_ast::AxleType::I32,
            NodeId::new(0),
        );
        let body = axle_ast::LambdaBody::Expression(Box::new(body_expr));

        // Codegen the lambda
        let result = codegen.codegen_lambda(&[param], &body, false);
        assert!(result.is_ok(), "Lambda codegen should succeed");

        // Verify the result is a pointer value (function pointer)
        if let Ok(val) = result {
            assert!(
                val.is_pointer_value(),
                "Lambda should return a function pointer"
            );
        }
    }

    #[test]
    fn test_lambda_with_block_body() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        // Set up a minimal function context for lambda block body
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let outer_func = codegen.module.add_function("outer", fn_type, None);
        codegen.current_function = Some(outer_func);

        // Create a lambda with block body
        let param = axle_ast::LambdaParam {
            name: "y".to_string(),
            param_type: Some(axle_ast::AxleType::I32),
        };

        let body_block = axle_ast::Block {
            statements: vec![],
            span: axle_ast::Span::dummy(),
        };
        let body = axle_ast::LambdaBody::Block(body_block);

        // Codegen the lambda
        let result = codegen.codegen_lambda(&[param], &body, false);
        assert!(result.is_ok(), "Lambda with block body should succeed");
    }
}
