use crate::codegen::Codegen;
use crate::error::CodegenError;
use axle_ast::expression::StringPart;
use axle_ast::Expression;
use axle_common::abi::fn_name;
use inkwell::values::BasicValueEnum;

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
        let mut result = match &parts[0] {
            StringPart::Literal(s) => self.codegen_string_literal(s)?,
            StringPart::Expression(expr) => self.codegen_expr_to_string(expr)?,
        };

        // Concatenate remaining parts
        for part in &parts[1..] {
            let next_val = match part {
                StringPart::Literal(s) => self.codegen_string_literal(s)?,
                StringPart::Expression(expr) => self.codegen_expr_to_string(expr)?,
            };

            result = self.codegen_string_concat(&result, &next_val)?;
        }

        Ok(result)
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
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to extract s1 pointer".to_string(),
            })?;

        let s1_len = self
            .builder
            .build_extract_value(s1_struct, 1, "s1_len")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to extract s1 length".to_string(),
            })?;

        let s2_ptr = self
            .builder
            .build_extract_value(s2_struct, 0, "s2_ptr")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to extract s2 pointer".to_string(),
            })?;

        let s2_len = self
            .builder
            .build_extract_value(s2_struct, 1, "s2_len")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to extract s2 length".to_string(),
            })?;

        // Call concat function
        let concat_fn =
            self.runtime_fns
                .get(fn_name::STRING_CONCAT)
                .copied()
                .ok_or(CodegenError::Internal {
                    message: format!("{} runtime function not declared", fn_name::STRING_CONCAT),
                })?;

        let result = self
            .builder
            .build_call(
                concat_fn,
                &[s1_ptr.into(), s1_len.into(), s2_ptr.into(), s2_len.into()],
                "string_concat",
            )
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit string concat call".to_string(),
            })?;

        result
            .try_as_basic_value()
            .left()
            .ok_or(CodegenError::Internal {
                message: "string concat returned void".to_string(),
            })
    }

    /// Convert i32/i64 to string via runtime function.
    fn codegen_int_to_string(
        &mut self,
        val: &BasicValueEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let to_string_fn =
            self.runtime_fns
                .get(fn_name::I64_TO_STRING)
                .copied()
                .ok_or(CodegenError::Internal {
                    message: format!("{} runtime function not declared", fn_name::I64_TO_STRING),
                })?;

        let result = self
            .builder
            .build_call(to_string_fn, &[(*val).into()], "int_to_string")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit int to string call".to_string(),
            })?;

        result
            .try_as_basic_value()
            .left()
            .ok_or(CodegenError::Internal {
                message: "int to string returned void".to_string(),
            })
    }

    /// Convert f32/f64 to string via runtime function.
    fn codegen_float_to_string(
        &mut self,
        val: &BasicValueEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let to_string_fn =
            self.runtime_fns
                .get(fn_name::F64_TO_STRING)
                .copied()
                .ok_or(CodegenError::Internal {
                    message: format!("{} runtime function not declared", fn_name::F64_TO_STRING),
                })?;

        let result = self
            .builder
            .build_call(to_string_fn, &[(*val).into()], "float_to_string")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit float to string call".to_string(),
            })?;

        result
            .try_as_basic_value()
            .left()
            .ok_or(CodegenError::Internal {
                message: "float to string returned void".to_string(),
            })
    }

    /// Convert boolean to string via runtime function.
    fn codegen_bool_to_string(
        &mut self,
        val: &BasicValueEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let to_string_fn =
            self.runtime_fns
                .get(fn_name::BOOL_TO_STRING)
                .copied()
                .ok_or(CodegenError::Internal {
                    message: format!("{} runtime function not declared", fn_name::BOOL_TO_STRING),
                })?;

        let result = self
            .builder
            .build_call(to_string_fn, &[(*val).into()], "bool_to_string")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit bool to string call".to_string(),
            })?;

        result
            .try_as_basic_value()
            .left()
            .ok_or(CodegenError::Internal {
                message: "bool to string returned void".to_string(),
            })
    }

    /// Convert char to string via runtime function.
    fn codegen_char_to_string(
        &mut self,
        val: &BasicValueEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let to_string_fn =
            self.runtime_fns
                .get(fn_name::CHAR_TO_STRING)
                .copied()
                .ok_or(CodegenError::Internal {
                    message: format!("{} runtime function not declared", fn_name::CHAR_TO_STRING),
                })?;

        let result = self
            .builder
            .build_call(to_string_fn, &[(*val).into()], "char_to_string")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit char to string call".to_string(),
            })?;

        result
            .try_as_basic_value()
            .left()
            .ok_or(CodegenError::Internal {
                message: "char to string returned void".to_string(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, Span};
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
        let entry_bb = context.append_basic_block(func, "entry");
        codegen.builder.position_at_end(entry_bb);
        codegen.current_function = Some(func);

        let expr = Expression::with_type(
            ExpressionKind::IntLiteral(42),
            Span::dummy(),
            axle_ast::AxleType::I32,
        );

        let parts = vec![
            StringPart::Literal("Value: ".to_string()),
            StringPart::Expression(Box::new(expr)),
        ];

        let result = codegen.codegen_string_interpolation(&parts);
        assert!(result.is_ok());
    }
}
