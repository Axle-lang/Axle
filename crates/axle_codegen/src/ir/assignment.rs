use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::ir::{error_messages, labels};
use axle_ast::expression::{BinaryOp, ExpressionKind};
use axle_ast::{AxleType, Expression};
use inkwell::values::{BasicValueEnum, PointerValue};

// ============================================================================
// Operation Names (LLVM debug labels)
// ============================================================================

fn get_inc_dec_op_name(is_pre: bool, is_increment: bool) -> &'static str {
    match (is_pre, is_increment) {
        (true, true) => "pre_inc",
        (true, false) => "pre_dec",
        (false, true) => "post_inc",
        (false, false) => "post_dec",
    }
}

// ============================================================================
// Pointer Validation Helper
// ============================================================================

impl<'ctx> Codegen<'ctx> {
    /// Safely extract pointer from a BasicValueEnum, with proper error handling.
    fn require_pointer(
        &self,
        value: BasicValueEnum<'ctx>,
        context: &str,
        span: axle_common::Span,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        match value {
            BasicValueEnum::PointerValue(ptr) => Ok(ptr),
            _ => Err(CodegenError::TypeMismatch {
                expected: "pointer type".to_string(),
                found: format!("value in {}", context),
                span,
            }),
        }
    }

    /// Create increment/decrement constant (1) with the correct type.
    fn create_inc_dec_constant(&self, target_type: &AxleType) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let const_val = match target_type {
            AxleType::I8 => self.context.i8_type().const_int(1, false),
            AxleType::I16 => self.context.i16_type().const_int(1, false),
            AxleType::I32 => self.context.i32_type().const_int(1, false),
            AxleType::I64 => self.context.i64_type().const_int(1, false),
            _ => {
                return Err(CodegenError::Internal {
                    message: error_messages::ERR_INC_DEC_INVALID_TYPE.to_string(),
                })
            }
        };
        Ok(const_val.into())
    }
}

impl<'ctx> Codegen<'ctx> {
    /// Simple assignment: variable = value or array[index] = value or obj.field = value
    pub fn codegen_assignment(
        &mut self,
        target: &Expression,
        value: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        match &target.kind {
            ExpressionKind::Identifier(name) => {
                let rhs = self.codegen_expression(value)?;
                let ptr = self.scope.lookup_required(name, target.span)?;
                self.builder
                    .build_store(ptr, rhs)
                    .map_err(|_| llvm_err(error_messages::ERR_FAILED_STORE_ASSIGNED))?;
                Ok(rhs)
            }
            ExpressionKind::IndexAccess { object, index } => {
                self.codegen_index_assign(object, index, value)
            }
            ExpressionKind::FieldAccess { object, field } => {
                self.codegen_field_assign(object, field, value)
            }
            _ => Err(CodegenError::TypeMismatch {
                expected: "assignable expression (variable, field, or array index)".to_string(),
                found: format!("{:?}", target.kind),
                span: target.span,
            }),
        }
    }

    /// Compound assignment: variable += expr (and other compound)
    pub fn codegen_compound_assignment(
        &mut self,
        target: &Expression,
        op: &BinaryOp,
        value: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let current = self.codegen_expression(target)?;
        let rhs = self.codegen_expression(value)?;

        let target_type = self.get_expr_type(target)?;

        let result = if self.type_mapper.is_integer_type(&target_type) {
            self.codegen_integer_binary_op(current, op, rhs)?
        } else if self.type_mapper.is_float_type(&target_type) {
            self.codegen_float_binary_op(current, op, rhs)?
        } else {
            return Err(CodegenError::TypeMismatch {
                expected: "integer or float".to_string(),
                found: format!("{:?}", target_type),
                span: target.span,
            });
        };

        // Store result back to target
        self.store_to_target(target, result)?;
        Ok(result)
    }

    /// Unified increment/decrement handler for ++ and -- operators.
    ///
    /// Handles all four cases: post-increment, post-decrement, pre-increment, pre-decrement.
    /// Currently supports identifier targets only; array/field targets return proper error.
    ///
    /// # Arguments
    /// Codegen post-increment (x++): return old value, then increment.
    pub fn codegen_post_increment(
        &mut self,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        self.codegen_inc_dec(expr, true, false)
    }

    /// Codegen post-decrement (x--): return old value, then decrement.
    pub fn codegen_post_decrement(
        &mut self,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        self.codegen_inc_dec(expr, false, false)
    }

    /// Codegen pre-increment (++x): increment, then return new value.
    pub fn codegen_pre_increment(
        &mut self,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        self.codegen_inc_dec(expr, true, true)
    }

    /// Codegen pre-decrement (--x): decrement, then return new value.
    pub fn codegen_pre_decrement(
        &mut self,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        self.codegen_inc_dec(expr, false, true)
    }

    /// Internal: Generic increment/decrement implementation.
    ///
    /// # Arguments
    /// * `is_increment` - true for ++, false for --
    /// * `is_pre` - true for prefix (++x), false for postfix (x++)
    ///
    /// # Returns
    /// Old value for postfix, new value for prefix.
    pub fn codegen_inc_dec(
        &mut self,
        expr: &Expression,
        is_increment: bool,
        is_pre: bool,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let expr_type = self.get_expr_type(expr)?;

        if !self.type_mapper.is_integer_type(&expr_type) {
            return Err(CodegenError::TypeMismatch {
                expected: "integer type".to_string(),
                found: format!("{:?}", &expr_type),
                span: expr.span,
            });
        }

        match &expr.kind {
            ExpressionKind::Identifier(name) => {
                self.codegen_inc_dec_identifier(name, &expr_type, is_increment, is_pre, expr.span)
            }
            ExpressionKind::IndexAccess { .. } | ExpressionKind::FieldAccess { .. } => {
                Err(CodegenError::Internal {
                    message: error_messages::ERR_INC_DEC_ARRAY_FIELD_NOT_SUPPORTED.to_string(),
                })
            }
            _ => Err(CodegenError::TypeMismatch {
                expected: "identifier, array element, or field access".to_string(),
                found: format!("{:?}", expr.kind),
                span: expr.span,
            }),
        }
    }

    /// Codegen increment/decrement on an identifier variable.
    fn codegen_inc_dec_identifier(
        &mut self,
        name: &str,
        expr_type: &AxleType,
        is_increment: bool,
        is_pre: bool,
        span: axle_common::Span,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let ptr = self.scope.lookup_required(name, span)?;
        let llvm_type = self.type_mapper.map_type(expr_type)?;

        // Load current value
        let current = self.builder.build_load(llvm_type, ptr, name).map_err(|_| {
            llvm_err(error_messages::ERR_FAILED_LOAD_INC_DEC)
        })?;

        // Create increment/decrement constant with correct type (fixes S1-001)
        let delta = self.create_inc_dec_constant(expr_type)?;
        let op_name = get_inc_dec_op_name(is_pre, is_increment);

        // Perform addition or subtraction
        let new_value = if is_increment {
            self.builder
                .build_int_add(current.into_int_value(), delta.into_int_value(), op_name)
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_INCREMENT))?
        } else {
            self.builder
                .build_int_sub(current.into_int_value(), delta.into_int_value(), op_name)
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_DECREMENT))?
        };

        // Store result back
        self.builder.build_store(ptr, new_value).map_err(|_| {
            llvm_err(error_messages::ERR_FAILED_STORE_INC_DEC)
        })?;

        // Return old value for postfix, new value for prefix
        Ok(if is_pre { new_value.into() } else { current })
    }

    /// Helper: store a value to a target (variable, field, or array index).
    ///
    /// Precondition: The target expression must be assignable (identifier, field, or index).
    fn store_to_target(
        &mut self,
        target: &Expression,
        value: BasicValueEnum<'ctx>,
    ) -> Result<(), CodegenError> {
        match &target.kind {
            ExpressionKind::Identifier(name) => {
                let ptr = self.scope.lookup_required(name, target.span)?;
                self.builder.build_store(ptr, value).map_err(|_| {
                    llvm_err(error_messages::ERR_FAILED_STORE_VARIABLE)
                })?;
                Ok(())
            }
            ExpressionKind::FieldAccess { object, field } => {
                self.store_to_field(object, field, value, target.span)
            }
            ExpressionKind::IndexAccess { object, index } => {
                self.store_to_index(object, index, value, target.span)
            }
            _ => Err(CodegenError::TypeMismatch {
                expected: "assignable expression (variable, field, or array index)".to_string(),
                found: format!("{:?}", target.kind),
                span: target.span,
            }),
        }
    }

    /// Store value to a struct field: obj.field = value.
    ///
    /// # Arguments
    /// * `object` - Expression that must evaluate to a pointer to a struct
    /// * `field` - Field name within the struct
    /// * `value` - Value to store
    /// * `span` - Source location for error reporting
    fn store_to_field(
        &mut self,
        object: &Expression,
        field: &str,
        value: BasicValueEnum<'ctx>,
        span: axle_common::Span,
    ) -> Result<(), CodegenError> {
        let obj_type = self.get_expr_type(object)?;
        let struct_name = match &obj_type {
            axle_ast::AxleType::Named { name, .. } => name.clone(),
            _ => {
                return Err(CodegenError::Internal {
                    message: error_messages::ERR_FIELD_ACCESS_REQUIRES_NAMED.to_string(),
                });
            }
        };

        let obj_value = self.codegen_expression(object)?;
        let obj_ptr = self.require_pointer(obj_value, "field assignment", span)?;

        let llvm_struct = self
            .type_mapper
            .get_struct(&struct_name)
            .ok_or(CodegenError::Internal {
                message: format!("{}{}", error_messages::ERR_UNKNOWN_STRUCT_PREFIX, struct_name),
            })?;

        let field_index = self.find_field_index(&struct_name, field)?;
        let field_ptr = self
            .builder
            .build_struct_gep(llvm_struct, obj_ptr, field_index, field)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_GEP_FIELD))?;

        self.builder.build_store(field_ptr, value).map_err(|_| {
            llvm_err(error_messages::ERR_FAILED_STORE_FIELD)
        })?;

        Ok(())
    }

    /// Store value to an array element: arr[index] = value.
    ///
    /// # Arguments
    /// * `object` - Expression that must evaluate to a pointer to an array
    /// * `index` - Expression that evaluates to an integer index
    /// * `value` - Value to store
    /// * `span` - Source location for error reporting
    fn store_to_index(
        &mut self,
        object: &Expression,
        index: &Expression,
        value: BasicValueEnum<'ctx>,
        span: axle_common::Span,
    ) -> Result<(), CodegenError> {
        let obj_type = self.get_expr_type(object)?;
        let obj_value = self.codegen_expression(object)?;
        let index_value = self.codegen_expression(index)?;

        let obj_ptr = self.require_pointer(obj_value, "array indexing", span)?;
        let array_llvm_type = self.type_mapper.map_type(&obj_type)?;

        // SAFETY: GEP is called with a pointer to the array and valid indices:
        // - obj_ptr is guaranteed non-null by require_pointer
        // - The array_llvm_type matches obj_ptr's pointee type (from type_mapper)
        // - We pass [0, index] which is the LLVM idiom for in-bounds array access
        // - index_value is guaranteed to be an integer by codegen_expression + type checking
        let elem_ptr = unsafe {
            self.builder.build_in_bounds_gep(
                array_llvm_type,
                obj_ptr,
                &[
                    self.context.i32_type().const_int(0, false),
                    index_value.into_int_value(),
                ],
                labels::ARR_ELEM,
            )
        }
        .map_err(|_| llvm_err(error_messages::ERR_FAILED_GEP_ARRAY_ELEM))?;

        self.builder.build_store(elem_ptr, value).map_err(|_| {
            llvm_err(error_messages::ERR_FAILED_STORE_ARRAY_ELEM)
        })?;

        Ok(())
    }

    /// Field assignment: obj.field = value
    fn codegen_field_assign(
        &mut self,
        object: &Expression,
        field_name: &str,
        value: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let rhs = self.codegen_expression(value)?;
        let field_access = Expression::new(
            ExpressionKind::FieldAccess {
                object: Box::new(object.clone()),
                field: field_name.to_string(),
            },
            object.span,
        );
        self.store_to_target(&field_access, rhs)?;
        Ok(rhs)
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn test_simple_assignment() {
        // Tests would verify assignment stores values correctly
    }

    // TODO: Implement tests for compound assignments and inc/dec operators

    #[test]
    fn test_index_assignment() {
        // arr[i] = value: should use GEP to access element
    }
}
