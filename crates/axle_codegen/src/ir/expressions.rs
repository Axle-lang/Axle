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
use crate::ir::error_messages;
use crate::ir::labels;
use axle_ast::{Expression, ExpressionKind};
use inkwell::values::BasicValueEnum;

impl<'ctx> Codegen<'ctx> {
    /// Generate LLVM code for an expression.
    pub fn codegen_expression(
        &mut self,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        match &expr.kind {
            ExpressionKind::IntLiteral(v) => self.codegen_int_literal(*v),

            ExpressionKind::FloatLiteral(v) => Ok(self.context.f64_type().const_float(*v).into()),

            ExpressionKind::BoolLiteral(v) => {
                Ok(self.context.bool_type().const_int(*v as u64, false).into())
            }

            ExpressionKind::CharLiteral(c) => {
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
                self.codegen_field_access(expr.id, object, field, &obj_type)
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
                self.codegen_field_access(expr.id, object, field, &obj_type)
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
                self.codegen_type_check_not(expr, check_type)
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
            ExpressionKind::ArenaAllocate { class_name, .. } => {
                self.codegen_arena_allocate_by_name(class_name)
            }
            ExpressionKind::RefcountIncrement { object } => self.codegen_refcount_increment(object),
            ExpressionKind::RefcountDecrement { object } => self.codegen_refcount_decrement(object),
            ExpressionKind::Block(block) => self.codegen_block_expression(block),
            ExpressionKind::Error => Err(CodegenError::Internal {
                message: error_messages::ERR_EXPRESSION_PARSING_FAILED.to_string(),
            }),
        }
    }

    /// Integer literal codegen.
    ///
    /// Literals that fit in i32 stay i32; anything wider is emitted as
    /// i64 so the value survives the LLVM const constructor and later
    /// widening coercions land on the correct type.
    fn codegen_int_literal(&self, v: i64) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let ty = if fits_in_i32(v) {
            self.context.i32_type()
        } else {
            self.context.i64_type()
        };
        Ok(ty.const_int(v as u64, true).into())
    }

    /// `expr !is Type` — bitwise-not the `expr is Type` result.
    fn codegen_type_check_not(
        &mut self,
        expr: &Expression,
        check_type: &axle_ast::AxleType,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let check = self.codegen_type_check(expr, check_type)?;
        let check_bool = check.into_int_value();
        self.builder
            .build_not(check_bool, labels::TYPE_CHECK_NOT)
            .map(|v| v.into())
            .map_err(|_| llvm_err("Failed to negate type check"))
    }

    /// Arena-allocated `ArenaAllocate { class_name, .. }` — builds the
    /// Named type wrapper and delegates to the existing allocator.
    ///
    /// Today's MVP treats arena allocation like stack alloca; a real
    /// arena would dispatch to a runtime function. Callers from the
    /// main dispatcher discard `args` / `generic_args` — there's no
    /// constructor call yet.
    fn codegen_arena_allocate_by_name(
        &mut self,
        class_name: &str,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let axle_type = axle_ast::AxleType::Named {
            name: class_name.to_string(),
            generic_args: vec![],
        };
        self.codegen_arena_allocate(&axle_type)
    }

    /// Block-as-expression: emit the block for its side effects and
    /// return a zero i32 placeholder (the block is in void context at
    /// this call site — match arm bodies like `1 => { println(\"one\"); }`).
    fn codegen_block_expression(
        &mut self,
        block: &axle_ast::Block,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        self.codegen_block(block)?;
        Ok(self.context.i32_type().const_zero().into())
    }

    /// Codegen for variable identifiers - loads from scope.
    fn codegen_identifier(
        &mut self,
        name: &str,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Implicit-self fallback: inside a synthesised method, `name`
        // may be a field of `self` with no corresponding local binding.
        // Mirror the sema rule (see expr_identifier::lookup_implicit_self_field)
        // by emitting a GEP-load on `self` when we have a `self` binding
        // and no local one.
        if self.scope.lookup(name).is_none() {
            if let Some(self_binding) = self.scope.lookup_binding("self").cloned() {
                let struct_name =
                    self.type_mapper.extract_named_type_name(&self_binding.ty).unwrap_or_else(|_| String::new());
                if !struct_name.is_empty() && self.type_mapper.is_class(&struct_name) {
                    // Load the actual class pointer from the self alloca.
                    let ptr_ty = self.context.ptr_type(inkwell::AddressSpace::default());
                    let self_ptr = self
                        .builder
                        .build_load(ptr_ty, self_binding.alloca, "self")
                        .map_err(|_| llvm_err("Failed to load self"))?
                        .into_pointer_value();
                    let llvm_struct = self.type_mapper.get_struct(&struct_name).ok_or(
                        CodegenError::Internal {
                            message: format!("Unknown struct: {}", struct_name),
                        },
                    )?;
                    if let Some(idx) = self.type_mapper.get_field_index(&struct_name, name) {
                        let field_ptr = self
                            .builder
                            .build_struct_gep(llvm_struct, self_ptr, idx, name)
                            .map_err(|_| llvm_err("Failed to GEP self field"))?;
                        let field_ty = self
                            .type_mapper
                            .get_field_type_by_name(&struct_name, name)
                            .ok_or(CodegenError::Internal {
                                message: format!(
                                    "Field '{}' not found on class '{}'",
                                    name, struct_name
                                ),
                            })?;
                        let llvm_field_ty = self.type_mapper.map_type(&field_ty)?;
                        return self
                            .builder
                            .build_load(llvm_field_ty, field_ptr, name)
                            .map_err(|_| llvm_err("Failed to load self.field"))
                            .map(|v| v.into());
                    }
                }
            }
        }

        let ptr = self.scope.lookup_required(name, expr.span)?;

        // IMPORTANT: For identifiers, we cannot trust type_map because compound expressions
        // (like binary operations) may have the same span.start as their operand identifiers.
        // Get the identifier's resolved type from semantic analysis.
        let resolved_type = self
            .get_expr_type(expr)
            .map_err(|_| CodegenError::Internal {
                message: format!(
                    "Cannot determine type for identifier '{}' at span {:?}. \
                    Variable exists in scope but type information is missing.",
                    name, expr.span
                ),
            })?;

        // Class instances are stored as pointers in scope (reference semantics).
        // Load as `ptr` instead of as the full struct type.
        let llvm_type = if let axle_ast::AxleType::Named { name: type_name, .. } = &resolved_type {
            if self.type_mapper.is_class(type_name) {
                // Class instances are stored as pointers; load the ptr, not the struct
                inkwell::types::BasicTypeEnum::PointerType(
                    self.context.ptr_type(inkwell::AddressSpace::default()),
                )
            } else {
                self.type_mapper.map_type(&resolved_type)?
            }
        } else {
            self.type_mapper.map_type(&resolved_type)?
        };
        self.builder.build_load(llvm_type, ptr, name).map_err(|_| {
            llvm_err(format!(
                "Failed to load variable '{}' of type {:?}",
                name, resolved_type
            ))
        })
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

            // Prefer the sema-resolved callee from CallGraph when available.
            // All current variants (Free / Constructor / Import) resolve to
            // the same LLVM function lookup by name, so we extract the name
            // from the resolved target to avoid relying on AST shape.
            let resolved_name = self
                .call_graph
                .get(expr.id)
                .map(|target| match target {
                    axle_sema::ir::ResolvedCallTarget::Free { name }
                    | axle_sema::ir::ResolvedCallTarget::Constructor { class_name: name }
                    | axle_sema::ir::ResolvedCallTarget::Import { name } => name.clone(),
                })
                .unwrap_or_else(|| name.clone());

            // Resolve and call function, extract return value
            let call_site = self.resolve_and_call(&resolved_name, args, expr.span)?;
            call_site
                .try_as_basic_value()
                .left()
                .ok_or(CodegenError::VoidValueExpected { span: expr.span })
        } else {
            Err(CodegenError::Internal {
                message: error_messages::ERR_ONLY_DIRECT_CALLS_MVP.to_string(),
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
                message: error_messages::ERR_ONLY_ADDRESS_OF_IDENTIFIERS.to_string(),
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

        // Allocate tuple on stack — entry-block helper avoids stack
        // growth when the tuple literal appears inside a loop.
        let alloca =
            self.create_entry_block_alloca_llvm(tuple_type.into(), labels::TUPLE_ALLOCA)?;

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
        _block: &axle_ast::Block,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Async blocks are not yet supported in this compiler version.
        // TODO(07-CONCURRENCY.md): Implement async blocks with state machine codegen
        // when async/await infrastructure is complete. This would require:
        // - Creating a closure from the block
        // - Building a state machine for yield points
        // - Implementing proper Future trait integration
        Err(CodegenError::Unsupported {
            feature: "async blocks".into(),
        })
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
                    message: error_messages::ERR_SCOPED_PATH_NOT_IDENTIFIER.to_string(),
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
                        message: error_messages::ERR_VARIANT_FUNC_VOID.to_string(),
                    })
            })
    }

    /// Codegen this: reference to current instance in method.
    pub fn codegen_this(&mut self) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Look up "self" in the current scope (first parameter of method)
        let ptr = self.scope
            .lookup(labels::SELF)
            .ok_or(CodegenError::Internal {
                message: error_messages::ERR_THIS_OUTSIDE_METHOD.to_string(),
            })?;

        // Load the actual *ClassName pointer from the alloca.
        // bind_parameters stores the class pointer INTO an alloca (alloca_self → *Counter).
        // We must load from it to get the usable *Counter pointer for struct GEP.
        let ptr_type = self.context.ptr_type(inkwell::AddressSpace::default());
        self.builder
            .build_load(ptr_type, ptr, labels::SELF)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_LOAD_THIS))
            .map(|v| v.into())
    }
}

/// `true` when `v` fits in a signed 32-bit integer.
fn fits_in_i32(v: i64) -> bool {
    (i32::MIN as i64) <= v && v <= (i32::MAX as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::types::AxleType;
    use axle_ast::{Expression, ExpressionKind, NodeId};
    use axle_common::Span;
    use inkwell::context::Context;

    /// Test that integer literals can be evaluated.
    #[test]
    fn test_codegen_integer_literal() {
        let context = Box::leak(Box::new(Context::create()));
        let mut codegen = Codegen::new(context, "test");

        let expr =
            Expression::with_type(ExpressionKind::IntLiteral(42), Span::dummy(), AxleType::I32, NodeId::new(0));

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
        NodeId::new(0),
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
            NodeId::new(0),
        );

        let result = codegen.codegen_expression(&expr);
        assert!(result.is_ok());
    }
}
