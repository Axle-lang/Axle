use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::emit::error_messages;
use crate::emit::labels;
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
    pub(crate) fn codegen_expr_to_string(
        &mut self,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let expr_val = self.codegen_expression(expr)?;
        let expr_type = self.get_expr_type(expr)?;

        match expr_type {
            axle_ast::AxleType::String => Ok(expr_val),
            // The runtime exposes one integer-to-string entry point
            // (`axle_i64_to_string`), so narrower integers are sign-
            // extended to i64 before the call.
            axle_ast::AxleType::I8
            | axle_ast::AxleType::I16
            | axle_ast::AxleType::I32
            | axle_ast::AxleType::I64 => {
                let widened = self.widen_int_to_i64(expr_val, "to_string_widen")?;
                self.codegen_int_to_string(&widened)
            }
            // Same story for floats: only `axle_f64_to_string` exists.
            axle_ast::AxleType::F32 | axle_ast::AxleType::F64 => {
                let widened = self.widen_float_to_f64(expr_val, "to_string_widen")?;
                self.codegen_float_to_string(&widened)
            }
            axle_ast::AxleType::Boolean => self.codegen_bool_to_string(&expr_val),
            axle_ast::AxleType::Char => self.codegen_char_to_string(&expr_val),
            _ => Err(CodegenError::Internal {
                message: format!("Cannot convert type {:?} to string", expr_type),
            }),
        }
    }

    /// Sign-extend an integer value to i64 if it's narrower; no-op
    /// when the value is already i64.
    fn widen_int_to_i64(
        &self,
        v: BasicValueEnum<'ctx>,
        name: &str,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let i64_ty = self.context.i64_type();
        let int_val = v.into_int_value();
        if int_val.get_type().get_bit_width() == 64 {
            return Ok(v);
        }
        let ext = self
            .builder
            .build_int_s_extend(int_val, i64_ty, name)
            .map_err(|_| llvm_err("Failed to widen int to i64"))?;
        Ok(ext.into())
    }

    /// Promote an f32 to f64; pass f64 through unchanged.
    fn widen_float_to_f64(
        &self,
        v: BasicValueEnum<'ctx>,
        name: &str,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let f64_ty = self.context.f64_type();
        let float_val = v.into_float_value();
        if float_val.get_type() == f64_ty {
            return Ok(v);
        }
        let ext = self
            .builder
            .build_float_ext(float_val, f64_ty, name)
            .map_err(|_| llvm_err("Failed to widen float to f64"))?;
        Ok(ext.into())
    }

    /// Concatenate two strings via `axle_string_concat`.
    ///
    /// The runtime uses an out-parameter for the result (see
    /// `axle_runtime::ffi::axle_string_concat` for the ABI rationale),
    /// so we allocate a `StringStruct` on the entry block's stack, pass
    /// its pointer as the first argument, then load the filled-in
    /// struct back into an LLVM value.
    pub(crate) fn codegen_string_concat(
        &mut self,
        s1: &BasicValueEnum<'ctx>,
        s2: &BasicValueEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let s1_struct = s1.into_struct_value();
        let s2_struct = s2.into_struct_value();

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

        // Allocate the out-slot and call `axle_string_concat(out, a_ptr,
        // a_len, b_ptr, b_len)`.
        let out = self.create_entry_block_alloca_llvm(
            self.type_mapper.string_struct_type().into(),
            "concat_out",
        )?;
        let concat_fn = self.get_runtime_function(fn_name::STRING_CONCAT)?;
        self.builder
            .build_call(
                concat_fn,
                &[
                    out.into(),
                    s1_ptr.into(),
                    s1_len.into(),
                    s2_ptr.into(),
                    s2_len.into(),
                ],
                "string_concat",
            )
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_STRING_CONCAT))?;

        // Load the filled-in StringStruct back as an LLVM value.
        self.builder
            .build_load(self.type_mapper.string_struct_type(), out, "concat_loaded")
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_STRING_CONCAT))
    }

    /// Call an `axle_*_to_string` runtime function for a value.
    ///
    /// Matches the out-param ABI: allocate a StringStruct slot on the
    /// entry block, pass its address as the first argument, call, then
    /// load the filled struct.
    fn call_to_string_runtime(
        &mut self,
        fn_key: &str,
        val: &BasicValueEnum<'ctx>,
        call_label: &str,
        void_err_msg: &str,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let to_string_fn = self.get_runtime_function(fn_key)?;
        let out = self.create_entry_block_alloca_llvm(
            self.type_mapper.string_struct_type().into(),
            &format!("{}_out", call_label),
        )?;
        self.builder
            .build_call(to_string_fn, &[out.into(), (*val).into()], call_label)
            .map_err(|_| llvm_err(void_err_msg))?;
        let result = self
            .builder
            .build_load(
                self.type_mapper.string_struct_type(),
                out,
                &format!("{}_loaded", call_label),
            )
            .map_err(|_| llvm_err(void_err_msg))?;
        Ok(result)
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
    ///
    /// `axle_bool_to_string` takes an `i32` on the ABI side (any non-
    /// zero means "true"). Axle booleans are `i1` in LLVM, so we
    /// zero-extend before the call.
    fn codegen_bool_to_string(
        &mut self,
        val: &BasicValueEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let i32_ty = self.context.i32_type();
        let widened = self
            .builder
            .build_int_z_extend(val.into_int_value(), i32_ty, "bool_as_i32")
            .map_err(|_| llvm_err("Failed to widen i1 to i32 for bool_to_string"))?;
        self.call_to_string_runtime(
            fn_name::BOOL_TO_STRING,
            &widened.into(),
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
