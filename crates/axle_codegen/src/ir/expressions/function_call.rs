//! `codegen_function_call` — free-function invocation.
use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::ir::{error_messages, labels};
use axle_ast::{Expression, ExpressionKind};
use inkwell::values::BasicValueEnum;
impl<'ctx> Codegen<'ctx> {
    pub(super) fn codegen_function_call(
        &mut self,
        callee: &Expression,
        args: &[Expression],
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if let ExpressionKind::Identifier(name) = &callee.kind {
            // Handle builtins print/println
            if name == labels::BUILTIN_PRINT || name == labels::BUILTIN_PRINTLN {
                return self.codegen_print_builtin(name, args);
            }
            // Prefer the sema-resolved callee from CallGraph when available.
            // All current variants (Free / Constructor / Import) resolve to
            // the same LLVM function lookup by name, so we extract the name
            // from the resolved target to avoid relying on AST shape.
            let resolved_name = self
                .call_graph
                .get(expr.id)
                .map(|target| match target {
                    axle_sema::ir::ResolvedCallTarget::Free { name }
                    | axle_sema::ir::ResolvedCallTarget::Constructor { class_name: name }
                    | axle_sema::ir::ResolvedCallTarget::Import { name } => name.clone(),
                })
                .unwrap_or_else(|| name.clone());
            // Resolve and call function, extract return value
            let call_site = self.resolve_and_call(&resolved_name, args, expr.span)?;
            call_site
                .try_as_basic_value()
                .left()
                .ok_or(CodegenError::VoidValueExpected { span: expr.span })
        } else {
            Err(CodegenError::Internal {
                message: error_messages::ERR_ONLY_DIRECT_CALLS_MVP.to_string(),
            })
        }
    }
}
