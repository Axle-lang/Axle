//! Expression code generation.
//!
//! The `codegen_expression` dispatcher delegates each `ExpressionKind`
//! arm to a thematic sibling module. Small atomic helpers that serve
//! just one branch stay here next to the dispatcher.
mod async_expr;
mod function_call;
mod identifier;
mod memory;
mod scoped;
mod ternary;
mod this_expr;
mod tuple;
#[cfg(test)]
mod tests;
use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::emit::error_messages;
use crate::emit::labels;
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
}
/// `true` when `v` fits in a signed 32-bit integer.
fn fits_in_i32(v: i64) -> bool {
    (i32::MIN as i64) <= v && v <= (i32::MAX as i64)
}
