use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::ir::error_messages;
use crate::ir::labels;
use axle_ast::expression::StringPart;
use axle_ast::Expression;
use axle_common::abi::fn_name;
use inkwell::values::{BasicValueEnum, PointerValue};

impl<'ctx> Codegen<'ctx> {
    /// Codegen string interpolation: "Hello ${name}!".
    pub fn codegen_string_interpolation(
        &mut self,
        parts: &[StringPart],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if parts.is_empty() {
            return self.codegen_string_literal("");
        }

        // Build up the interpolated string by concatenating all parts
        let mut result = self.codegen_string_part(&parts[0])?;

        // Concatenate remaining parts
        for part in &parts[1..] {
            let next_val = self.codegen_string_part(part)?;
            result = self.codegen_string_concat(&result, &next_val)?;
        }

        Ok(result)
    }

    /// Codegen a single string part (literal or expression).
    fn codegen_string_part(
        &mut self,
        part: &StringPart,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        match part {
            StringPart::Literal(s) => self.codegen_string_literal(s),
            StringPart::Expression(expr) => self.codegen_expr_to_string(expr),
        }
    }

    /// Convert an expression to a string value.
    fn codegen_expr_to_string(
        &mut self,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let expr_val = self.codegen_expression(expr)?;
        let expr_type = self.get_expr_type(expr)?;

        match expr_type {
            axle_ast::AxleType::String => Ok(expr_val),
            axle_ast::AxleType::I32 | axle_ast::AxleType::I64 => {
                self.codegen_int_to_string(&expr_val)
            }
            axle_ast::AxleType::F32 | axle_ast::AxleType::F64 => {
                self.codegen_float_to_string(&expr_val)
            }
            axle_ast::AxleType::Boolean => self.codegen_bool_to_string(&expr_val),
            axle_ast::AxleType::Char => self.codegen_char_to_string(&expr_val),
            _ => Err(CodegenError::Internal {
                message: format!("Cannot convert type {:?} to string", expr_type),
            }),
        }
    }

    /// Concatenate two strings: result = s1 + s2.
    fn codegen_string_concat(
        &mut self,
        s1: &BasicValueEnum<'ctx>,
        s2: &BasicValueEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Call runtime function: axle_string_concat(s1_ptr, s1_len, s2_ptr, s2_len)
        let s1_struct = s1.into_struct_value();
        let s2_struct = s2.into_struct_value();

        // Extract pointers and lengths
        let s1_ptr = self
            .builder
            .build_extract_value(s1_struct, 0, "s1_ptr")
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_EXTRACT_S1_PTR))?;

        let s1_len = self
            .builder
            .build_extract_value(s1_struct, 1, "s1_len")
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_EXTRACT_S1_LEN))?;

        let s2_ptr = self
            .builder
            .build_extract_value(s2_struct, 0, "s2_ptr")
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_EXTRACT_S2_PTR))?;

        let s2_len = self
            .builder
            .build_extract_value(s2_struct, 1, "s2_len")
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_EXTRACT_S2_LEN))?;

        // Call concat function
        let concat_fn = self.get_runtime_function(fn_name::STRING_CONCAT)?;

        let result = self
            .builder
            .build_call(
                concat_fn,
                &[s1_ptr.into(), s1_len.into(), s2_ptr.into(), s2_len.into()],
                "string_concat",
            )
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_STRING_CONCAT))?;

        result
            .try_as_basic_value()
            .left()
            .ok_or(CodegenError::Internal {
                message: error_messages::ERR_STRING_CONCAT_VOID.to_string(),
            })
    }

    /// Call a to-string runtime function for a value.
    fn call_to_string_runtime(
        &mut self,
        fn_key: &str,
        val: &BasicValueEnum<'ctx>,
        call_label: &str,
        void_err_msg: &str,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let to_string_fn = self.get_runtime_function(fn_key)?;

        let result = self
            .builder
            .build_call(to_string_fn, &[(*val).into()], call_label)
            .map_err(|_| llvm_err(void_err_msg))?;

        result
            .try_as_basic_value()
            .left()
            .ok_or(CodegenError::Internal {
                message: void_err_msg.to_string(),
            })
    }

    /// Convert i32/i64 to string via runtime function.
    fn codegen_int_to_string(
        &mut self,
        val: &BasicValueEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        self.call_to_string_runtime(
            fn_name::I64_TO_STRING,
            val,
            "int_to_string",
            error_messages::ERR_FAILED_INT_TO_STRING,
        )
    }

    /// Convert f32/f64 to string via runtime function.
    fn codegen_float_to_string(
        &mut self,
        val: &BasicValueEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        self.call_to_string_runtime(
            fn_name::F64_TO_STRING,
            val,
            "float_to_string",
            error_messages::ERR_FAILED_FLOAT_TO_STRING,
        )
    }

    /// Convert boolean to string via runtime function.
    fn codegen_bool_to_string(
        &mut self,
        val: &BasicValueEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        self.call_to_string_runtime(
            fn_name::BOOL_TO_STRING,
            val,
            "bool_to_string",
            error_messages::ERR_FAILED_BOOL_TO_STRING,
        )
    }

    /// Convert char to string via runtime function.
    fn codegen_char_to_string(
        &mut self,
        val: &BasicValueEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        self.call_to_string_runtime(
            fn_name::CHAR_TO_STRING,
            val,
            "char_to_string",
            error_messages::ERR_FAILED_CHAR_TO_STRING,
        )
    }

    fn build_string_value(
        &self,
        ptr: PointerValue<'ctx>,
        len: u64,
    ) -> BasicValueEnum<'ctx> {
        let len_val = self.context.i64_type().const_int(len, false);
        let string_struct = self.context.struct_type(
            &[ptr.get_type().into(), self.context.i64_type().into()],
            false,
        );
        string_struct
            .const_named_struct(&[ptr.into(), len_val.into()])
            .into()
    }

    pub fn codegen_string_literal(
        &mut self,
        s: &str,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        const C_STRING_NULL_TERMINATOR: u32 = 1;

        if let Some(global) = self.string_constants.get(s) {
            let ptr = global.as_pointer_value();
            return Ok(self.build_string_value(ptr, s.len() as u64));
        }

        let bytes = s.as_bytes();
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
        Ok(self.build_string_value(ptr, bytes.len() as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, NodeId, Span};
    use inkwell::context::Context;

    #[test]
    fn test_string_interpolation_empty() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        let result = codegen.codegen_string_interpolation(&[]);
        assert!(result.is_ok());
    }

    #[test]
    fn test_string_interpolation_literal_only() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        let parts = vec![StringPart::Literal("Hello".to_string())];
        let result = codegen.codegen_string_interpolation(&parts);
        assert!(result.is_ok());
    }

    #[test]
    fn test_string_interpolation_with_int() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        // Create a dummy function context for LLVM instruction building
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let func = codegen.module.add_function("test_interp", fn_type, None);
        let entry_bb = context.append_basic_block(func, labels::ENTRY);
        codegen.builder.position_at_end(entry_bb);
        codegen.current_function = Some(func);

        let expr = Expression::with_type(
            ExpressionKind::IntLiteral(42),
            Span::dummy(),
            axle_ast::AxleType::I32,
        NodeId::new(0),
        );

        let parts = vec![
            StringPart::Literal("Value: ".to_string()),
            StringPart::Expression(Box::new(expr)),
        ];

        let result = codegen.codegen_string_interpolation(&parts);
        assert!(result.is_ok());
    }
}
