//! `codegen_scoped_path` — `Namespace::Name` (enum-style variant access).
use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::emit::error_messages;
use axle_ast::Expression;
use inkwell::values::BasicValueEnum;
impl<'ctx> Codegen<'ctx> {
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
}
