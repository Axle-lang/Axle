//! `codegen_ternary` — `cond ? then : else` codegen.
use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::emit::{error_messages, labels};
use axle_ast::Expression;
use inkwell::values::BasicValueEnum;
impl<'ctx> Codegen<'ctx> {
    pub(super) fn codegen_ternary(
        &mut self,
        condition: &Expression,
        then_expr: &Expression,
        else_expr: &Expression,
        _expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let cond = self.codegen_expression(condition)?;
        let then_val = self.codegen_expression(then_expr)?;
        let else_val = self.codegen_expression(else_expr)?;
        let cond_bool = cond.into_int_value();
        self.builder
            .build_select(cond_bool, then_val, else_val, labels::TERNARY)
            .map_err(|_| llvm_err("Failed to build ternary select"))
    }
}
