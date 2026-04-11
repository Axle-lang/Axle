//! Expression code generation.
//!
//! Converts typed AST expressions to LLVM IR values, including:
//! - Literals (int, float, string, char, bool, null)
//! - Variable lookups and assignments
//! - Binary and unary operations
//! - Function and method calls
//! - Dereference, address-of operations
//! - Ternary conditional expressions

use crate::codegen::Codegen;
use crate::error::CodegenError;
use axle_ast::{AxleType, Expression, ExpressionKind};
use axle_common::abi::fn_name;
use axle_common::NodeKey;
use inkwell::values::BasicValueEnum;

/// C string null terminator size (required by C string conventions)
const C_STRING_NULL_TERMINATOR: u32 = 1;

/// Format string for printing f64 values with maximum precision
const FMT_F64_PRECISION: &str = "%.15g";

impl<'ctx> Codegen<'ctx> {
    /// Generate LLVM code for an expression.
    pub fn codegen_expression(
        &mut self,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        match &expr.kind {
            ExpressionKind::IntLiteral(v) => {
                Ok(self.context.i32_type().const_int(*v as u64, true).into())
            }

            ExpressionKind::FloatLiteral(v) => Ok(self.context.f64_type().const_float(*v).into()),

            ExpressionKind::BoolLiteral(v) => {
                Ok(self.context.bool_type().const_int(*v as u64, false).into())
            }

            ExpressionKind::CharLiteral(c) => {
                // Character as i32 (Unicode codepoint)
                Ok(self
                    .context
                    .i32_type()
                    .const_int(*c as u32 as u64, false)
                    .into())
            }

            ExpressionKind::StringLiteral(s) => self.codegen_string_literal(s),

            ExpressionKind::NullLiteral => Ok(self
                .context
                .ptr_type(Default::default())
                .const_null()
                .into()),

            ExpressionKind::Identifier(name) => self.codegen_identifier(name, expr),

            ExpressionKind::Binary { left, op, right } => {
                self.codegen_binary_op(left, op, right, expr)
            }

            ExpressionKind::Unary { op, operand } => self.codegen_unary_op(op, operand, expr),

            ExpressionKind::Assignment { target, value } => self.codegen_assignment(target, value),

            ExpressionKind::FunctionCall {
                callee,
                args,
                generic_args: _,
            } => self.codegen_function_call(callee, args, expr),

            ExpressionKind::ArrayInit(elements) => self.codegen_array_init(elements),

            ExpressionKind::FieldAccess { object, field } => {
                let obj_type = self.get_expr_type(object)?;
                self.codegen_field_access(object, field, &obj_type)
            }

            ExpressionKind::IndexAccess { object, index } => {
                self.codegen_index_access(object, index)
            }

            ExpressionKind::Dereference(inner) => self.codegen_dereference(inner, expr),

            ExpressionKind::AddressOf(inner) => self.codegen_address_of(inner, expr),

            ExpressionKind::Ternary {
                condition,
                then_expr,
                else_expr,
            } => self.codegen_ternary(condition, then_expr, else_expr, expr),

            ExpressionKind::StringInterpolation(parts) => self.codegen_string_interpolation(parts),
            ExpressionKind::This => self.codegen_this(),
            ExpressionKind::SafeFieldAccess { object, field } => {
                // MVP: Same as regular field access (full null safety checking deferred)
                let obj_type = self.get_expr_type(object)?;
                self.codegen_field_access(object, field, &obj_type)
            }
            ExpressionKind::ScopedPath { namespace, name } => {
                self.codegen_scoped_path(namespace, name)
            }
            ExpressionKind::MethodCall {
                object,
                method,
                args,
                generic_args: _,
            } => self.codegen_method_call(object, method, args),
            ExpressionKind::Malloc { target_type, count } => {
                self.codegen_malloc(target_type, count)
            }
            ExpressionKind::New {
                class_name,
                args,
                generic_args: _,
            } => self.codegen_new(class_name, args),
            ExpressionKind::Spawn(expr) => self.codegen_spawn(expr),
            ExpressionKind::AsyncBlock(expr) => self.codegen_async_block(expr),
            ExpressionKind::StructInit { name, fields } => self.codegen_struct_init(name, fields),
            ExpressionKind::TupleInit(elements) => self.codegen_tuple_init(elements),
            ExpressionKind::Cast { expr, target_type } => self.codegen_cast(expr, target_type),
            ExpressionKind::TypeCheck { expr, check_type } => {
                self.codegen_type_check(expr, check_type)
            }
            ExpressionKind::TypeCheckNot { expr, check_type } => {
                // Negate the result of type check
                let check = self.codegen_type_check(expr, check_type)?;
                let check_bool = check.into_int_value();
                self.builder
                    .build_not(check_bool, "type_check_not")
                    .map(|v| v.into())
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to negate type check".to_string(),
                    })
            }
            ExpressionKind::Lambda {
                params,
                body,
                is_async,
            } => self.codegen_lambda(params, body, *is_async),
            ExpressionKind::CompoundAssignment { target, op, value } => {
                self.codegen_compound_assignment(target, op, value)
            }
            ExpressionKind::PostIncrement(expr) => self.codegen_post_increment(expr),
            ExpressionKind::PostDecrement(expr) => self.codegen_post_decrement(expr),
            ExpressionKind::PreIncrement(expr) => self.codegen_pre_increment(expr),
            ExpressionKind::PreDecrement(expr) => self.codegen_pre_decrement(expr),
            ExpressionKind::Await { future, timeout } => self.codegen_await(future, timeout),
            ExpressionKind::Match { value, arms } => self.codegen_match(value, arms),
            ExpressionKind::ArenaAllocate {
                class_name,
                args: _,
                generic_args: _,
            } => {
                // For now, treat arena allocation like New (allocate on stack)
                // Real arena allocation would use arena_allocate runtime function
                let axle_type = axle_ast::AxleType::Named {
                    name: class_name.clone(),
                    generic_args: vec![],
                };
                self.codegen_arena_allocate(&axle_type)
            }
            ExpressionKind::RefcountIncrement { object } => self.codegen_refcount_increment(object),
            ExpressionKind::RefcountDecrement { object } => self.codegen_refcount_decrement(object),
            ExpressionKind::Error => Err(CodegenError::Internal {
                message: "Expression parsing failed (error node)".to_string(),
            }),
        }
    }

    /// Codegen for variable identifiers - loads from scope.
    fn codegen_identifier(
        &mut self,
        name: &str,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let ptr = self.scope.lookup_required(name, expr.span)?;

        let resolved_type = self.get_expr_type(expr)?;

        let llvm_type = self.type_mapper.map_type(&resolved_type)?;
        self.builder
            .build_load(llvm_type, ptr, name)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to load variable value".to_string(),
            })
    }

    pub fn codegen_string_literal(
        &mut self,
        s: &str,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Create a global string constant
        if let Some(global) = self.string_constants.get(s) {
            let ptr = global.as_pointer_value();
            let len = self.context.i64_type().const_int(s.len() as u64, false);
            let string_struct = self.context.struct_type(
                &[ptr.get_type().into(), self.context.i64_type().into()],
                false,
            );
            return Ok(string_struct
                .const_named_struct(&[ptr.into(), len.into()])
                .into());
        }

        let bytes = s.as_bytes();
        // +1 for the null terminator required by C string conventions
        let array_type = self
            .context
            .i8_type()
            .array_type(bytes.len() as u32 + C_STRING_NULL_TERMINATOR);
        let global = self.module.add_global(
            array_type,
            None,
            &format!(".str.{}", self.string_constants.len()),
        );
        global.set_initializer(&self.context.const_string(bytes, true));
        global.set_constant(true);

        self.string_constants.insert(s.to_string(), global);

        let ptr = global.as_pointer_value();
        let len = self.context.i64_type().const_int(bytes.len() as u64, false);
        let string_struct = self.context.struct_type(
            &[ptr.get_type().into(), self.context.i64_type().into()],
            false,
        );
        Ok(string_struct
            .const_named_struct(&[ptr.into(), len.into()])
            .into())
    }

    /// Codegen for function calls (identifier must be a function).
    fn codegen_function_call(
        &mut self,
        callee: &Expression,
        args: &[Expression],
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if let ExpressionKind::Identifier(name) = &callee.kind {
            // Handle builtins print/println
            if name == "print" || name == "println" {
                return self.codegen_print_builtin(name, args);
            }

            // Look up function in user-defined functions first, then in runtime functions
            let function = self
                .functions
                .get(name)
                .copied()
                .or_else(|| self.runtime_fns.get(name).copied())
                .ok_or(CodegenError::UndefinedFunction {
                    function_name: name.clone(),
                    span: expr.span,
                })?;

            let arg_values: Result<Vec<_>, _> = args
                .iter()
                .map(|a| self.codegen_expression(a).map(|v| v.into()))
                .collect();
            let arg_values = arg_values?;

            let call_site = self
                .builder
                .build_call(function, &arg_values, "call")
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to emit function call".to_string(),
                })?;

            // Functions may return void (no value) or a value
            call_site
                .try_as_basic_value()
                .left()
                .ok_or(CodegenError::LlvmError {
                    message: "Function call returned void but value expected".to_string(),
                })
        } else {
            Err(CodegenError::Internal {
                message: "Only direct function calls supported (MVP limitation)".to_string(),
            })
        }
    }

    /// Resolve printf variant: determine format string and function name based on type.
    /// Returns (format_str_value, printf_arg, printf_fn_name)
    fn resolve_printf_variant(
        &mut self,
        arg_type: &AxleType,
        arg_value: BasicValueEnum<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, BasicValueEnum<'ctx>, &'static str), CodegenError> {
        match arg_type {
            AxleType::I32 => {
                let fmt = self.codegen_string_literal("%d")?;
                Ok((fmt, arg_value, fn_name::PRINTF_D))
            }
            AxleType::I64 => {
                let fmt = self.codegen_string_literal("%ld")?;
                Ok((fmt, arg_value, fn_name::PRINTF_D))
            }
            AxleType::F32 => {
                let fmt = self.codegen_string_literal("%f")?;
                Ok((fmt, arg_value, fn_name::PRINTF_F))
            }
            AxleType::F64 => {
                let fmt = self.codegen_string_literal(FMT_F64_PRECISION)?;
                Ok((fmt, arg_value, fn_name::PRINTF_F))
            }
            AxleType::Boolean => {
                let fmt = self.codegen_string_literal("%d")?;
                Ok((fmt, arg_value, fn_name::PRINTF_D))
            }
            AxleType::Char => {
                let fmt = self.codegen_string_literal("%c")?;
                Ok((fmt, arg_value, fn_name::PRINTF_D))
            }
            AxleType::String => {
                let fmt = self.codegen_string_literal("%s")?;
                let string_ptr = arg_value.into_struct_value();
                let ptr_val = self
                    .builder
                    .build_extract_value(string_ptr, 0, "str_ptr")
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to extract string pointer".to_string(),
                    })?;
                Ok((fmt, ptr_val, fn_name::PRINTF_S))
            }
            _ => Err(CodegenError::Internal {
                message: format!("print() does not support type {:?}", arg_type),
            }),
        }
    }

    /// Emit a printf call with format and argument.
    fn emit_printf_call(
        &mut self,
        format_str: BasicValueEnum<'ctx>,
        printf_arg: BasicValueEnum<'ctx>,
        printf_fn_name: &str,
    ) -> Result<(), CodegenError> {
        // Extract format string pointer from struct (first field)
        let format_struct = format_str.into_struct_value();
        let format_ptr = self
            .builder
            .build_extract_value(format_struct, 0, "fmt_ptr")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to extract format string pointer".to_string(),
            })?;

        // Get the appropriate printf function and call it
        let printf_fn = self
            .runtime_fns
            .get(printf_fn_name)
            .copied()
            .ok_or(CodegenError::Internal {
                message: format!("{} runtime function not declared", printf_fn_name),
            })?;

        self.builder
            .build_call(
                printf_fn,
                &[format_ptr.into(), printf_arg.into()],
                "axle_printf_call",
            )
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit printf call".to_string(),
            })?;

        Ok(())
    }

    /// Emit a newline via printf (for println).
    fn emit_newline(&mut self) -> Result<(), CodegenError> {
        let printf_0_fn = self
            .runtime_fns
            .get(fn_name::PRINTF_0)
            .copied()
            .ok_or(CodegenError::Internal {
                message: format!("{} runtime function not declared", fn_name::PRINTF_0),
            })?;

        let newline_fmt = self.codegen_string_literal("\n")?;
        let newline_struct = newline_fmt.into_struct_value();
        let newline_ptr = self
            .builder
            .build_extract_value(newline_struct, 0, "nl_ptr")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to extract newline pointer".to_string(),
            })?;

        self.builder
            .build_call(printf_0_fn, &[newline_ptr.into()], "axle_printf_nl")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit printf_0 newline call".to_string(),
            })?;

        Ok(())
    }

    /// Emit printf call for print/println builtin.
    fn codegen_print_builtin(
        &mut self,
        builtin_name: &str,
        args: &[Expression],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if args.is_empty() {
            return Err(CodegenError::Internal {
                message: "print() requires at least one argument".to_string(),
            });
        }

        if args.len() > 1 {
            return Err(CodegenError::Internal {
                message: "print() takes exactly one argument (MVP)".to_string(),
            });
        }

        let arg = &args[0];
        let arg_value = self.codegen_expression(arg)?;

        // Look up the type from the type_map using the expression's span
        let arg_type = self
            .type_map
            .get(&NodeKey::new(arg.span.start))
            .cloned()
            .ok_or(CodegenError::Internal {
                message: "print() argument type not resolved in type map".to_string(),
            })?;

        let (format_str, printf_arg, printf_fn_name) =
            self.resolve_printf_variant(&arg_type, arg_value)?;

        self.emit_printf_call(format_str, printf_arg, printf_fn_name)?;

        if builtin_name == "println" {
            self.emit_newline()?;
        }

        // print/println return void, but we're in an expression context expecting a value
        // Return a dummy i32(0) that won't be used
        Ok(self.context.i32_type().const_int(0, false).into())
    }

    fn codegen_dereference(
        &mut self,
        inner: &Expression,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let ptr = self.codegen_expression(inner)?;

        let inner_type = self.get_expr_type(expr)?;

        let llvm_type = self.type_mapper.map_type(&inner_type)?;
        self.builder
            .build_load(llvm_type, ptr.into_pointer_value(), "deref")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to dereference pointer".to_string(),
            })
    }

    /// Codegen for address-of operator (&expr).
    fn codegen_address_of(
        &mut self,
        inner: &Expression,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if let ExpressionKind::Identifier(name) = &inner.kind {
            let ptr = self.scope.lookup_required(name, inner.span)?;
            Ok(ptr.into())
        } else {
            Err(CodegenError::InvalidMemoryOperation {
                message: "Can only take address of identifiers (MVP limitation)".to_string(),
                span: expr.span,
            })
        }
    }

    fn codegen_ternary(
        &mut self,
        condition: &Expression,
        then_expr: &Expression,
        else_expr: &Expression,
        _expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let cond = self.codegen_expression(condition)?;
        let then_val = self.codegen_expression(then_expr)?;
        let else_val = self.codegen_expression(else_expr)?;

        let cond_bool = cond.into_int_value();

        self.builder
            .build_select(cond_bool, then_val, else_val, "ternary")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to build ternary select".to_string(),
            })
    }

    /// Codegen tuple initialization: (expr1, expr2, ...)
    fn codegen_tuple_init(
        &mut self,
        elements: &[Expression],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // MVP: Create anonymous tuple struct type and allocate on stack
        let field_types: Result<Vec<_>, _> = elements
            .iter()
            .map(|e| {
                let t = self.get_expr_type(e)?;
                self.type_mapper.map_type(&t)
            })
            .collect();
        let field_types = field_types?;

        // Create anonymous struct type for tuple
        let tuple_type = self.context.struct_type(&field_types, false);

        // Allocate tuple on stack
        let alloca = self
            .builder
            .build_alloca(tuple_type, "tuple_alloca")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to allocate tuple".to_string(),
            })?;

        // Initialize each element
        for (i, elem_expr) in elements.iter().enumerate() {
            let elem_val = self.codegen_expression(elem_expr)?;
            let elem_ptr = self
                .builder
                .build_struct_gep(tuple_type, alloca, i as u32, &format!("tuple_elem_{}", i))
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to get tuple element pointer".to_string(),
                })?;
            self.builder
                .build_store(elem_ptr, elem_val)
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to store tuple element".to_string(),
                })?;
        }

        Ok(alloca.into())
    }

    /// Codegen async block: MVP executes the block and returns spawn future.
    /// Full implementation would create a state machine and return AsyncFuture<T>.
    fn codegen_async_block(
        &mut self,
        block: &axle_ast::Block,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // MVP: Treat async block like spawn - execute the block and call spawn runtime
        self.codegen_block(block)?;

        // Call the spawn runtime function
        let spawn_fn = self
            .runtime_fns
            .get(fn_name::SPAWN)
            .copied()
            .ok_or(CodegenError::Internal {
                message: format!("{} runtime function not declared", fn_name::SPAWN),
            })?;

        let result = self
            .builder
            .build_call(spawn_fn, &[], "async_block_spawn")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit async block spawn call".to_string(),
            })?;

        result
            .try_as_basic_value()
            .left()
            .ok_or(CodegenError::Internal {
                message: "spawn should return a value".to_string(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::types::AxleType;
    use axle_ast::{Expression, ExpressionKind};
    use axle_common::Span;
    use inkwell::context::Context;

    /// Test that integer literals can be evaluated.
    #[test]
    fn test_codegen_integer_literal() {
        let context = Box::leak(Box::new(Context::create()));
        let mut codegen = Codegen::new(context, "test");

        let expr =
            Expression::with_type(ExpressionKind::IntLiteral(42), Span::dummy(), AxleType::I32);

        let result = codegen.codegen_expression(&expr);
        assert!(result.is_ok());
    }

    /// Test that float literals can be evaluated.
    #[test]
    fn test_codegen_float_literal() {
        let context = Box::leak(Box::new(Context::create()));
        let mut codegen = Codegen::new(context, "test");

        let expr = Expression::with_type(
            ExpressionKind::FloatLiteral(3.14),
            Span::dummy(),
            AxleType::F64,
        );

        let result = codegen.codegen_expression(&expr);
        assert!(result.is_ok());
    }

    /// Test that boolean literals can be evaluated.
    #[test]
    fn test_codegen_bool_literal() {
        let context = Box::leak(Box::new(Context::create()));
        let mut codegen = Codegen::new(context, "test");

        let expr = Expression::with_type(
            ExpressionKind::BoolLiteral(true),
            Span::dummy(),
            AxleType::Boolean,
        );

        let result = codegen.codegen_expression(&expr);
        assert!(result.is_ok());
    }
}
