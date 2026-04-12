//! Output/printing code generation.
//!
//! Handles print and println builtin functions with printf integration.

use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::ir::error_messages;
use crate::ir::labels;
use axle_ast::{AxleType, Expression};
use axle_common::abi::fn_name;
use axle_common::NodeKey;
use inkwell::values::BasicValueEnum;

impl<'ctx> Codegen<'ctx> {
    /// Resolve printf variant: format string, argument, and function name for a given type.
    fn resolve_printf_variant(
        &mut self,
        arg_type: &AxleType,
        arg_value: BasicValueEnum<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, BasicValueEnum<'ctx>, &'static str), CodegenError> {
        match arg_type {
            AxleType::I32 => {
                let fmt = self.codegen_string_literal(labels::FMT_INT)?;
                Ok((fmt, arg_value, fn_name::PRINTF_D))
            }
            AxleType::I64 => {
                let fmt = self.codegen_string_literal(labels::FMT_INT64)?;
                Ok((fmt, arg_value, fn_name::PRINTF_D))
            }
            AxleType::F32 => {
                let fmt = self.codegen_string_literal(labels::FMT_FLOAT)?;
                Ok((fmt, arg_value, fn_name::PRINTF_F))
            }
            AxleType::F64 => {
                let fmt = self.codegen_string_literal(labels::FMT_F64_PRECISION)?;
                Ok((fmt, arg_value, fn_name::PRINTF_F))
            }
            AxleType::Boolean => {
                let fmt = self.codegen_string_literal(labels::FMT_INT)?;
                Ok((fmt, arg_value, fn_name::PRINTF_D))
            }
            AxleType::Char => {
                let fmt = self.codegen_string_literal(labels::FMT_CHAR)?;
                Ok((fmt, arg_value, fn_name::PRINTF_D))
            }
            AxleType::String => {
                let fmt = self.codegen_string_literal(labels::FMT_STRING)?;
                let string_ptr = arg_value.into_struct_value();
                let ptr_val = self
                    .builder
                    .build_extract_value(string_ptr, 0, "str_ptr")
                    .map_err(|_| llvm_err(error_messages::ERR_EXTRACT_STRING_PTR))?;
                Ok((fmt, ptr_val, fn_name::PRINTF_S))
            }
            _ => Err(CodegenError::Internal {
                message: format!("print() does not support type {:?}", arg_type),
            }),
        }
    }

    /// Emit a printf call with format and argument.
    fn emit_printf_call(
        &mut self,
        format_str: BasicValueEnum<'ctx>,
        printf_arg: BasicValueEnum<'ctx>,
        printf_fn_name: &str,
    ) -> Result<(), CodegenError> {
        // Extract format string pointer from struct (first field)
        let format_struct = format_str.into_struct_value();
        let format_ptr = self
            .builder
            .build_extract_value(format_struct, 0, "fmt_ptr")
            .map_err(|_| llvm_err(error_messages::ERR_EXTRACT_FMT_PTR))?;

        // Get the appropriate printf function using the canonical helper
        let printf_fn = self.get_runtime_function(printf_fn_name)?;

        self.builder
            .build_call(
                printf_fn,
                &[format_ptr.into(), printf_arg.into()],
                labels::PRINTF_CALL,
            )
            .map_err(|_| llvm_err(error_messages::ERR_EMIT_PRINTF))?;

        Ok(())
    }

    /// Emit a newline via printf (for println).
    fn emit_newline(&mut self) -> Result<(), CodegenError> {
        let printf_0_fn = self.get_runtime_function(fn_name::PRINTF_0)?;

        let newline_fmt = self.codegen_string_literal(labels::FMT_NEWLINE)?;
        let newline_struct = newline_fmt.into_struct_value();
        let newline_ptr = self
            .builder
            .build_extract_value(newline_struct, 0, "nl_ptr")
            .map_err(|_| llvm_err(error_messages::ERR_EXTRACT_NEWLINE_PTR))?;

        self.builder
            .build_call(printf_0_fn, &[newline_ptr.into()], labels::PRINTF_NL_CALL)
            .map_err(|_| llvm_err(error_messages::ERR_EMIT_PRINTF_NEWLINE))?;

        Ok(())
    }

    /// Codegen print/println builtin: emit printf call with newline if needed.
    pub fn codegen_print_builtin(
        &mut self,
        builtin_name: &str,
        args: &[Expression],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if args.is_empty() {
            return Err(CodegenError::Internal {
                message: error_messages::ERR_PRINT_NO_ARGS.to_string(),
            });
        }

        if args.len() > 1 {
            return Err(CodegenError::Internal {
                message: error_messages::ERR_PRINT_ONE_ARG_ONLY.to_string(),
            });
        }

        let arg = &args[0];
        let arg_value = self.codegen_expression(arg)?;

        // Look up the type from the type_map using the expression's span
        let arg_type = self
            .type_map
            .get(&NodeKey::new(arg.span.start))
            .cloned()
            .ok_or(CodegenError::Internal {
                message: error_messages::ERR_PRINT_TYPE_NOT_RESOLVED.to_string(),
            })?;

        let (format_str, printf_arg, printf_fn_name) =
            self.resolve_printf_variant(&arg_type, arg_value)?;

        self.emit_printf_call(format_str, printf_arg, printf_fn_name)?;

        if builtin_name == labels::BUILTIN_PRINTLN {
            self.emit_newline()?;
        }

        // print/println return void, but we're in an expression context expecting a value
        // Return a dummy i32(0) that won't be used
        Ok(self.context.i32_type().const_int(0, false).into())
    }
}
