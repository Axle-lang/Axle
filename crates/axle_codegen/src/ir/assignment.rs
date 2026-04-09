use crate::codegen::Codegen;
use crate::error::CodegenError;
use axle_ast::expression::{BinaryOp, ExpressionKind};
use axle_ast::Expression;
use inkwell::values::BasicValueEnum;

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
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to store assigned value".to_string(),
                    })?;
                Ok(rhs)
            }
            ExpressionKind::IndexAccess { object, index } => {
                self.codegen_index_assign(object, index, value)
            }
            ExpressionKind::FieldAccess { object, field } => {
                self.codegen_field_assign(object, field, value)
            }
            _ => Err(CodegenError::Internal {
                message: "Invalid assignment target".to_string(),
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

    /// Post-increment: expr++ (returns old value)
    #[allow(clippy::needless_borrow)]
    pub fn codegen_post_increment(
        &mut self,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let expr_type = self.get_expr_type(expr)?;

        if !self.type_mapper.is_integer_type(&expr_type) {
            return Err(CodegenError::TypeMismatch {
                expected: "integer".to_string(),
                found: format!("{:?}", &expr_type),
                span: expr.span,
            });
        }

        if let ExpressionKind::Identifier(name) = &expr.kind {
            let ptr = self.scope.lookup_required(name, expr.span)?;
            let llvm_type = self.type_mapper.map_type(&expr_type)?;
            let current = self.builder.build_load(llvm_type, ptr, name).map_err(|_| {
                CodegenError::LlvmError {
                    message: "Failed to load value for post-increment".to_string(),
                }
            })?;

            let one = self.context.i32_type().const_int(1, false);
            let new_value = self
                .builder
                .build_int_add(current.into_int_value(), one, "post_inc")
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to increment value".to_string(),
                })?;

            self.builder
                .build_store(ptr, new_value)
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to store incremented value".to_string(),
                })?;

            Ok(current) // Return old value
        } else {
            Err(CodegenError::Internal {
                message: "Post-increment only valid on variables".to_string(),
            })
        }
    }

    /// Post-decrement: expr-- (returns old value)
    #[allow(clippy::needless_borrow)]
    pub fn codegen_post_decrement(
        &mut self,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let expr_type = expr.resolved_type.as_ref().ok_or(CodegenError::Internal {
            message: "Post-decrement without resolved type".to_string(),
        })?;

        if !self.type_mapper.is_integer_type(&expr_type) {
            return Err(CodegenError::TypeMismatch {
                expected: "integer".to_string(),
                found: format!("{:?}", &expr_type),
                span: expr.span,
            });
        }

        if let ExpressionKind::Identifier(name) = &expr.kind {
            let ptr = self.scope.lookup_required(name, expr.span)?;
            let llvm_type = self.type_mapper.map_type(&expr_type)?;
            let current = self.builder.build_load(llvm_type, ptr, name).map_err(|_| {
                CodegenError::LlvmError {
                    message: "Failed to load value for post-decrement".to_string(),
                }
            })?;

            let one = self.context.i32_type().const_int(1, false);
            let new_value = self
                .builder
                .build_int_sub(current.into_int_value(), one, "post_dec")
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to decrement value".to_string(),
                })?;

            self.builder
                .build_store(ptr, new_value)
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to store decremented value".to_string(),
                })?;

            Ok(current) // Return old value
        } else {
            Err(CodegenError::Internal {
                message: "Post-decrement only valid on variables".to_string(),
            })
        }
    }

    /// Pre-increment: ++expr (returns new value)
    #[allow(clippy::needless_borrow)]
    pub fn codegen_pre_increment(
        &mut self,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let expr_type = expr.resolved_type.as_ref().ok_or(CodegenError::Internal {
            message: "Pre-increment without resolved type".to_string(),
        })?;

        if !self.type_mapper.is_integer_type(&expr_type) {
            return Err(CodegenError::TypeMismatch {
                expected: "integer".to_string(),
                found: format!("{:?}", &expr_type),
                span: expr.span,
            });
        }

        if let ExpressionKind::Identifier(name) = &expr.kind {
            let ptr = self.scope.lookup_required(name, expr.span)?;
            let llvm_type = self.type_mapper.map_type(&expr_type)?;
            let current = self.builder.build_load(llvm_type, ptr, name).map_err(|_| {
                CodegenError::LlvmError {
                    message: "Failed to load value for pre-increment".to_string(),
                }
            })?;

            let one = self.context.i32_type().const_int(1, false);
            let new_value = self
                .builder
                .build_int_add(current.into_int_value(), one, "pre_inc")
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to increment value".to_string(),
                })?;

            self.builder
                .build_store(ptr, new_value)
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to store incremented value".to_string(),
                })?;

            Ok(new_value.into()) // Return new value
        } else {
            Err(CodegenError::Internal {
                message: "Pre-increment only valid on variables".to_string(),
            })
        }
    }

    /// Pre-decrement: --expr (returns new value)
    #[allow(clippy::needless_borrow)]
    pub fn codegen_pre_decrement(
        &mut self,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let expr_type = expr.resolved_type.as_ref().ok_or(CodegenError::Internal {
            message: "Pre-decrement without resolved type".to_string(),
        })?;

        if !self.type_mapper.is_integer_type(&expr_type) {
            return Err(CodegenError::TypeMismatch {
                expected: "integer".to_string(),
                found: format!("{:?}", &expr_type),
                span: expr.span,
            });
        }

        if let ExpressionKind::Identifier(name) = &expr.kind {
            let ptr = self.scope.lookup_required(name, expr.span)?;
            let llvm_type = self.type_mapper.map_type(&expr_type)?;
            let current = self.builder.build_load(llvm_type, ptr, name).map_err(|_| {
                CodegenError::LlvmError {
                    message: "Failed to load value for pre-decrement".to_string(),
                }
            })?;

            let one = self.context.i32_type().const_int(1, false);
            let new_value = self
                .builder
                .build_int_sub(current.into_int_value(), one, "pre_dec")
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to decrement value".to_string(),
                })?;

            self.builder
                .build_store(ptr, new_value)
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to store decremented value".to_string(),
                })?;

            Ok(new_value.into()) // Return new value
        } else {
            Err(CodegenError::Internal {
                message: "Pre-decrement only valid on variables".to_string(),
            })
        }
    }

    /// Helper: store a value to a target (variable, field, or array index)
    fn store_to_target(
        &mut self,
        target: &Expression,
        value: BasicValueEnum<'ctx>,
    ) -> Result<(), CodegenError> {
        match &target.kind {
            ExpressionKind::Identifier(name) => {
                let ptr = self.scope.lookup_required(name, target.span)?;
                self.builder
                    .build_store(ptr, value)
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to store to variable".to_string(),
                    })?;
                Ok(())
            }
            ExpressionKind::FieldAccess { object, field } => {
                let obj_type = self.get_expr_type(object)?;
                let struct_name = match &obj_type {
                    axle_ast::AxleType::Named { name, .. } => name.clone(),
                    _ => {
                        return Err(CodegenError::Internal {
                            message: "Field access requires named type".to_string(),
                        })
                    }
                };
                let obj_value = self.codegen_expression(object)?;
                let obj_ptr = obj_value.into_pointer_value();
                let llvm_struct =
                    self.type_mapper
                        .get_struct(&struct_name)
                        .ok_or(CodegenError::Internal {
                            message: format!("Unknown struct: {}", struct_name),
                        })?;
                let field_index = self.find_field_index(&struct_name, field)?;
                let field_ptr = self
                    .builder
                    .build_struct_gep(llvm_struct, obj_ptr, field_index, field)
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to get field pointer".to_string(),
                    })?;
                self.builder.build_store(field_ptr, value).map_err(|_| {
                    CodegenError::LlvmError {
                        message: "Failed to store field".to_string(),
                    }
                })?;
                Ok(())
            }
            ExpressionKind::IndexAccess { object, index } => {
                let obj_type = self.get_expr_type(object)?;
                let obj_value = self.codegen_expression(object)?;
                let index_value = self.codegen_expression(index)?;
                let array_llvm_type = self.type_mapper.map_type(&obj_type)?;

                let elem_ptr = unsafe {
                    self.builder.build_in_bounds_gep(
                        array_llvm_type,
                        obj_value.into_pointer_value(),
                        &[
                            self.context.i32_type().const_int(0, false),
                            index_value.into_int_value(),
                        ],
                        "arr_elem",
                    )
                }
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to get array element".to_string(),
                })?;
                self.builder
                    .build_store(elem_ptr, value)
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to store array element".to_string(),
                    })?;
                Ok(())
            }
            _ => Err(CodegenError::Internal {
                message: "Invalid assignment target".to_string(),
            }),
        }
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

    #[test]
    fn test_compound_add_assign() {
        // x += 5: load x, add 5, store back
    }

    #[test]
    fn test_post_increment() {
        // x++: returns old value, stores incremented
    }

    #[test]
    fn test_pre_increment() {
        // ++x: returns new value, stores incremented
    }

    #[test]
    fn test_post_decrement() {
        // x--: returns old value, stores decremented
    }

    #[test]
    fn test_pre_decrement() {
        // --x: returns new value, stores decremented
    }

    #[test]
    fn test_field_assignment() {
        // obj.field = value: should use GEP to access field
    }

    #[test]
    fn test_index_assignment() {
        // arr[i] = value: should use GEP to access element
    }
}
