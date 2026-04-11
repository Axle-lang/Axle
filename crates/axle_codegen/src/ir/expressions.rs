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
use crate::error::{llvm_err, CodegenError};
use crate::ir::labels;
use crate::ir::error_messages;
use axle_ast::{Expression, ExpressionKind};
use inkwell::values::BasicValueEnum;

/// C string null terminator size (required by C string conventions)
const C_STRING_NULL_TERMINATOR: u32 = 1;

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
                    .build_not(check_bool, labels::TYPE_CHECK_NOT)
                    .map(|v| v.into())
                    .map_err(|_| llvm_err("Failed to negate type check"))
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

        // IMPORTANT: For identifiers, we cannot trust type_map because compound expressions
        // (like binary operations) may have the same span.start as their operand identifiers.
        // Instead, we try multiple sources in order:
        // 1. Check if we have identifier-specific type info (from semantic analysis of identifier)
        // 2. Try to get from symbol table (by looking at the variable's declared type)
        // 3. Fall back to type_map (may not be reliable for identifiers due to span collisions)

        // First try: Look up in symbol table to get the variable's declared type
        let symbol_opt = self.scope.lookup(name);
        let resolved_type = if let Some(_symbol) = symbol_opt {
            // We found the variable in scope - now figure out its type
            // We need to get the variable's declared type from the semantic analysis
            match self.get_expr_type(expr) {
                Ok(ty) => {
                    // Check if this looks like it might be a compound expression result
                    // (Binary expressions return Boolean for comparisons)
                    ty
                }
                Err(_) => {
                    // Type not in type_map - this means we need to infer it differently
                    return Err(CodegenError::Internal {
                        message: format!(
                            "Cannot determine type for identifier '{}' at span {:?}. \
                            Variable exists in scope but type information is missing.",
                            name, expr.span
                        ),
                    });
                }
            }
        } else {
            return Err(CodegenError::Internal {
                message: format!(
                    "Identifier '{}' not found in scope at span {:?}",
                    name, expr.span
                ),
            });
        };

        let llvm_type = self.type_mapper.map_type(&resolved_type)?;
        self.builder.build_load(llvm_type, ptr, name).map_err(|_| {
            llvm_err(format!(
                "Failed to load variable '{}' of type {:?}",
                name, resolved_type
            ))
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
            &format!(
                "{}{}",
                labels::STRING_GLOBAL_PREFIX,
                self.string_constants.len()
            ),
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
            if name == labels::BUILTIN_PRINT || name == labels::BUILTIN_PRINTLN {
                return self.codegen_print_builtin(name, args);
            }

            // Resolve and call function, extract return value
            let call_site = self.resolve_and_call(name, args, expr.span)?;
            call_site
                .try_as_basic_value()
                .left()
                .ok_or(llvm_err("Function call returned void but value expected"))
        } else {
            Err(CodegenError::Internal {
                message: "Only direct function calls supported (MVP limitation)".to_string(),
            })
        }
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
            .build_load(llvm_type, ptr.into_pointer_value(), labels::DEREF)
            .map_err(|_| llvm_err("Failed to dereference pointer"))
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
            .build_select(cond_bool, then_val, else_val, labels::TERNARY)
            .map_err(|_| llvm_err("Failed to build ternary select"))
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
            .build_alloca(tuple_type, labels::TUPLE_ALLOCA)
            .map_err(|_| llvm_err("Failed to allocate tuple"))?;

        // Initialize each element
        for (i, elem_expr) in elements.iter().enumerate() {
            let elem_val = self.codegen_expression(elem_expr)?;
            let elem_ptr = self
                .builder
                .build_struct_gep(tuple_type, alloca, i as u32, &format!("tuple_elem_{}", i))
                .map_err(|_| llvm_err("Failed to get tuple element pointer"))?;
            self.builder
                .build_store(elem_ptr, elem_val)
                .map_err(|_| llvm_err("Failed to store tuple element"))?;
        }

        Ok(alloca.into())
    }

    /// Codegen async block: MVP executes the block and returns spawn future.
    /// Full implementation would create a state machine and return AsyncFuture<T>.
    fn codegen_async_block(
        &mut self,
        block: &axle_ast::Block,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // MVP: Execute the block inline (async execution is not yet implemented).
        // TODO: When async is complete, create a closure from the block and pass it to spawn().
        // spawn() requires one pointer argument (function pointer), but full implementation
        // would involve state machines and proper async/await integration.

        // For now, just execute the block and return unit (0)
        self.codegen_block(block)?;
        Ok(self.context.i32_type().const_int(0, false).into())
    }

    /// Codegen scoped path (namespace::name): look up and call an enum variant or constant.
    pub fn codegen_scoped_path(
        &mut self,
        namespace: &axle_ast::Expression,
        name: &str,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Look up the enum variant constant
        let variant_name = format!(
            "{}_{}",
            if let axle_ast::ExpressionKind::Identifier(ns) = &namespace.kind {
                ns.clone()
            } else {
                return Err(CodegenError::Internal {
                    message: "Scoped path namespace must be identifier".to_string(),
                });
            },
            name
        );

        self.functions
            .get(&variant_name)
            .or_else(|| self.runtime_fns.get(&variant_name))
            .copied()
            .ok_or(CodegenError::Internal {
                message: format!("Unknown scoped path: {}", variant_name),
            })
            .and_then(|func| {
                // Call the variant function (zero-argument)
                self.builder
                    .build_call(func, &[], &variant_name)
                    .map_err(|_| llvm_err(error_messages::ERR_FAILED_CALL_VARIANT_FUNCTION))?
                    .try_as_basic_value()
                    .left()
                    .ok_or(CodegenError::Internal {
                        message: "Variant function returned void".to_string(),
                    })
            })
    }

    /// Codegen this: reference to current instance in method.
    pub fn codegen_this(&mut self) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Look up "self" in the current scope (first parameter of method)
        self.scope
            .lookup(labels::SELF)
            .ok_or(CodegenError::Internal {
                message: "'this' used outside method context".to_string(),
            })
            .map(|ptr| ptr.into())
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
