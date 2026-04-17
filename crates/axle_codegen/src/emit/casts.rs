use crate::codegen::Codegen;
use crate::error::{internal_err, llvm_err, CodegenError};
use crate::emit::{error_messages, labels};
use axle_ast::Expression;
use inkwell::values::BasicValueEnum;

impl<'ctx> Codegen<'ctx> {
    /// Codegen cast: expr as Type (type conversion).
    /// Dispatch casting based on source and target types.
    pub fn codegen_cast(
        &mut self,
        expr: &Expression,
        target_type: &axle_ast::AxleType,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let value = self.codegen_expression(expr)?;
        let source_type = self.get_expr_type(expr)?;

        self.dispatch_cast(&source_type, target_type, value)
    }

    /// Dispatch cast to the appropriate conversion handler based on type pair.
    fn dispatch_cast(
        &mut self,
        source_type: &axle_ast::AxleType,
        target_type: &axle_ast::AxleType,
        value: BasicValueEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Check and dispatch based on type combinations
        if self.is_int_to_int_cast(source_type, target_type) {
            self.cast_int_to_int(value, source_type, target_type)
        } else if self.is_int_to_float_cast(source_type, target_type) {
            self.cast_int_to_float(value, target_type)
        } else if self.is_float_to_int_cast(source_type, target_type) {
            self.cast_float_to_int(value, target_type)
        } else if self.is_float_to_float_cast(source_type, target_type) {
            self.cast_float_to_float(value, target_type)
        } else if self.is_pointer_to_pointer_cast(source_type, target_type) {
            Ok(value) // Pointer to pointer (no-op, opaque pointers)
        } else {
            Err(internal_err(format!(
                "Unsupported cast from {:?} to {:?}",
                source_type, target_type
            )))
        }
    }

    /// Check if cast is integer to integer.
    fn is_int_to_int_cast(&self, source: &axle_ast::AxleType, target: &axle_ast::AxleType) -> bool {
        self.type_mapper.is_integer_type(source) && self.type_mapper.is_integer_type(target)
    }

    /// Check if cast is integer to float.
    fn is_int_to_float_cast(
        &self,
        source: &axle_ast::AxleType,
        target: &axle_ast::AxleType,
    ) -> bool {
        self.type_mapper.is_integer_type(source) && self.type_mapper.is_float_type(target)
    }

    /// Check if cast is float to integer.
    fn is_float_to_int_cast(
        &self,
        source: &axle_ast::AxleType,
        target: &axle_ast::AxleType,
    ) -> bool {
        self.type_mapper.is_float_type(source) && self.type_mapper.is_integer_type(target)
    }

    /// Check if cast is float to float.
    fn is_float_to_float_cast(
        &self,
        source: &axle_ast::AxleType,
        target: &axle_ast::AxleType,
    ) -> bool {
        self.type_mapper.is_float_type(source) && self.type_mapper.is_float_type(target)
    }

    /// Check if cast is pointer to pointer.
    fn is_pointer_to_pointer_cast(
        &self,
        source: &axle_ast::AxleType,
        target: &axle_ast::AxleType,
    ) -> bool {
        matches!(source, axle_ast::AxleType::Pointer(_))
            && matches!(target, axle_ast::AxleType::Pointer(_))
    }

    /// Cast between integer types (truncate or sign-extend).
    fn cast_int_to_int(
        &mut self,
        value: BasicValueEnum<'ctx>,
        source_type: &axle_ast::AxleType,
        target_type: &axle_ast::AxleType,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let int_val = value.into_int_value();
        let target_llvm = self.type_mapper.map_type(target_type)?;
        let target_int_type = target_llvm.into_int_type();

        let source_bits = self.get_int_bits(source_type);
        let target_bits = self.get_int_bits(target_type);

        if source_bits < target_bits {
            self.builder
                .build_int_s_extend(int_val, target_int_type, "sext")
                .map(|v| v.into())
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_SIGN_EXTEND))
        } else if source_bits > target_bits {
            self.builder
                .build_int_truncate(int_val, target_int_type, "trunc")
                .map(|v| v.into())
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_TRUNCATE))
        } else {
            Ok(value)
        }
    }

    /// Cast from integer to float.
    fn cast_int_to_float(
        &mut self,
        value: BasicValueEnum<'ctx>,
        target_type: &axle_ast::AxleType,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let int_val = value.into_int_value();
        let target_llvm = self.type_mapper.map_type(target_type)?;
        let target_float_type = target_llvm.into_float_type();

        self.builder
            .build_signed_int_to_float(int_val, target_float_type, "sitof")
            .map(|v| v.into())
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_INT_CAST_FLOAT))
    }

    /// Cast from float to integer.
    fn cast_float_to_int(
        &mut self,
        value: BasicValueEnum<'ctx>,
        target_type: &axle_ast::AxleType,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let float_val = value.into_float_value();
        let target_llvm = self.type_mapper.map_type(target_type)?;
        let target_int_type = target_llvm.into_int_type();

        self.builder
            .build_float_to_signed_int(float_val, target_int_type, "ftos")
            .map(|v| v.into())
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_FLOAT_CAST_INT))
    }

    /// Cast between float types.
    fn cast_float_to_float(
        &mut self,
        value: BasicValueEnum<'ctx>,
        target_type: &axle_ast::AxleType,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let float_val = value.into_float_value();
        let target_llvm = self.type_mapper.map_type(target_type)?;
        let target_float_type = target_llvm.into_float_type();

        self.builder
            .build_float_cast(float_val, target_float_type, "fcast")
            .map(|v| v.into())
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_CAST_FLOAT))
    }

    /// Codegen type check: expr is Type.
    ///
    /// # Known Limitation (B94)
    /// This always returns `true` — runtime type tags are not yet implemented.
    /// The `is` operator is a no-op at runtime; use explicit casts or sema-level type checks instead.
    pub fn codegen_type_check(
        &mut self,
        _expr: &Expression,
        _check_type: &axle_ast::AxleType,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // TODO: implement runtime type tag checks
        eprintln!("warning: `is` type-check always returns true (not yet implemented)");
        Ok(self.context.bool_type().const_int(1, false).into())
    }

    /// Codegen scoped path: Namespace::name (e.g., Color::Red for enum variant).

    /// Helper: Get bit width of integer type.
    fn get_int_bits(&self, ty: &axle_ast::AxleType) -> u32 {
        match ty {
            axle_ast::AxleType::I8 => 8,
            axle_ast::AxleType::I16 => 16,
            axle_ast::AxleType::I32 => 32,
            axle_ast::AxleType::I64 => 64,
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, NodeId, Span};
    use inkwell::context::Context;

    #[test]
    fn test_cast_i32_to_i64() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        // Create a dummy function context for LLVM instruction building
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let func = codegen.module.add_function("test_func", fn_type, None);
        let entry_bb = context.append_basic_block(func, labels::ENTRY);
        codegen.builder.position_at_end(entry_bb);
        codegen.current_function = Some(func);

        let expr = Expression::with_type(
            ExpressionKind::IntLiteral(42),
            Span::dummy(),
            axle_ast::AxleType::I32,
        NodeId::new(0),
        );

        let result = codegen.codegen_cast(&expr, &axle_ast::AxleType::I64);
        assert!(result.is_ok());
    }

    #[test]
    fn test_cast_i64_to_i32() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        // Create a dummy function context for LLVM instruction building
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let func = codegen.module.add_function("test_func2", fn_type, None);
        let entry_bb = context.append_basic_block(func, labels::ENTRY);
        codegen.builder.position_at_end(entry_bb);
        codegen.current_function = Some(func);

        let expr = Expression::with_type(
            ExpressionKind::IntLiteral(100),
            Span::dummy(),
            axle_ast::AxleType::I64,
            NodeId::new(0),
        );

        let result = codegen.codegen_cast(&expr, &axle_ast::AxleType::I32);
        assert!(result.is_ok());
    }

    #[test]
    fn test_cast_i32_to_f64() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        // Create a dummy function context for LLVM instruction building
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let func = codegen.module.add_function("test_func3", fn_type, None);
        let entry_bb = context.append_basic_block(func, labels::ENTRY);
        codegen.builder.position_at_end(entry_bb);
        codegen.current_function = Some(func);

        let expr = Expression::with_type(
            ExpressionKind::IntLiteral(42),
            Span::dummy(),
            axle_ast::AxleType::I32,
            NodeId::new(0),
        );

        let result = codegen.codegen_cast(&expr, &axle_ast::AxleType::F64);
        assert!(result.is_ok());
    }

    #[test]
    fn test_cast_f64_to_i32() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        // Create a dummy function context for LLVM instruction building
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let func = codegen.module.add_function("test_func4", fn_type, None);
        let entry_bb = context.append_basic_block(func, labels::ENTRY);
        codegen.builder.position_at_end(entry_bb);
        codegen.current_function = Some(func);

        let expr = Expression::with_type(
            ExpressionKind::FloatLiteral(3.14),
            Span::dummy(),
            axle_ast::AxleType::F64,
            NodeId::new(0),
        );

        let result = codegen.codegen_cast(&expr, &axle_ast::AxleType::I32);
        assert!(result.is_ok());
    }

    #[test]
    fn test_type_check() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        let expr = Expression::with_type(
            ExpressionKind::IntLiteral(42),
            Span::dummy(),
            axle_ast::AxleType::I32,
            NodeId::new(0),
        );

        let result = codegen.codegen_type_check(&expr, &axle_ast::AxleType::I32);
        assert!(result.is_ok());
    }
}
