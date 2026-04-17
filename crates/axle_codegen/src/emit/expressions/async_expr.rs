//! `codegen_async_block` — async-expression placeholder.
use crate::codegen::Codegen;
use crate::error::CodegenError;
use axle_ast::Block;
use inkwell::values::BasicValueEnum;
impl<'ctx> Codegen<'ctx> {
    pub(super) fn codegen_async_block(
        &mut self,
        _block: &axle_ast::Block,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Async blocks are not yet supported in this compiler version.
        // TODO(07-CONCURRENCY.md): Implement async blocks with state machine codegen
        // when async/await infrastructure is complete. This would require:
        // - Creating a closure from the block
        // - Building a state machine for yield points
        // - Implementing proper Future trait integration
        Err(CodegenError::Unsupported {
            feature: "async blocks".into(),
        })
    }
}
