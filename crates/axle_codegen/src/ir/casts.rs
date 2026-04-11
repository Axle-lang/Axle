use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::ir::labels;
use crate::ir::error_messages;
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

        match (&source_type, target_type) {
            // Integer to integer: truncate or extend
            (
                axle_ast::AxleType::I8
                | axle_ast::AxleType::I16
                | axle_ast::AxleType::I32
                | axle_ast::AxleType::I64,
                axle_ast::AxleType::I8
                | axle_ast::AxleType::I16
                | axle_ast::AxleType::I32
                | axle_ast::AxleType::I64,
            ) => self.cast_int_to_int(value, &source_type, target_type),
            // Integer to float
            (
                axle_ast::AxleType::I8
                | axle_ast::AxleType::I16
                | axle_ast::AxleType::I32
                | axle_ast::AxleType::I64,
                axle_ast::AxleType::F32 | axle_ast::AxleType::F64,
            ) => self.cast_int_to_float(value, target_type),
            // Float to integer
            (
                axle_ast::AxleType::F32 | axle_ast::AxleType::F64,
                axle_ast::AxleType::I8
                | axle_ast::AxleType::I16
                | axle_ast::AxleType::I32
                | axle_ast::AxleType::I64,
            ) => self.cast_float_to_int(value, target_type),
            // Float to float
            (
                axle_ast::AxleType::F32 | axle_ast::AxleType::F64,
                axle_ast::AxleType::F32 | axle_ast::AxleType::F64,
            ) => self.cast_float_to_float(value, target_type),
            // Pointer to pointer (no-op, opaque pointers)
            (axle_ast::AxleType::Pointer(_), axle_ast::AxleType::Pointer(_)) => Ok(value),
            _ => Err(CodegenError::Internal {
                message: format!(
                    "Unsupported cast from {:?} to {:?}",
                    source_type, target_type
                ),
            }),
        }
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
    pub fn codegen_type_check(
        &mut self,
        _expr: &Expression,
        _check_type: &axle_ast::AxleType,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // For now, always return true for MVP
        // Real implementation would check type tags at runtime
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
    use axle_ast::{Expression, ExpressionKind, Span};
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
        );

        let result = codegen.codegen_type_check(&expr, &axle_ast::AxleType::I32);
        assert!(result.is_ok());
    }
}
