//! `codegen_dereference` / `codegen_address_of` — pointer primitives.
use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::emit::{error_messages, labels};
use axle_ast::{Expression, ExpressionKind};
use inkwell::values::BasicValueEnum;
impl<'ctx> Codegen<'ctx> {
    pub(super) fn codegen_dereference(
        &mut self,
        inner: &Expression,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let ptr = self.codegen_expression(inner)?;
        let inner_type = self.get_expr_type(expr)?;
        let llvm_type = self.type_mapper.map_type(&inner_type)?;
        self.builder
            .build_load(llvm_type, ptr.into_pointer_value(), labels::DEREF)
            .map_err(|_| llvm_err("Failed to dereference pointer"))
    }
    /// Codegen for address-of operator (&expr).
    pub(super) fn codegen_address_of(
        &mut self,
        inner: &Expression,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if let ExpressionKind::Identifier(name) = &inner.kind {
            let ptr = self.scope.lookup_required(name, inner.span)?;
            Ok(ptr.into())
        } else {
            Err(CodegenError::InvalidMemoryOperation {
                message: error_messages::ERR_ONLY_ADDRESS_OF_IDENTIFIERS.to_string(),
                span: expr.span,
            })
        }
    }
}
