//! Shared helper functions for IR generation.
//!
//! Contains reusable logic for block management, GEP calculations, and other
//! common LLVM IR generation patterns.

use crate::codegen::Codegen;
use crate::error::{internal_err, llvm_err, CodegenError};
use crate::ir::error_messages;

impl<'ctx> Codegen<'ctx> {
    /// Ensure a block has a terminator, branching to target if needed.
    ///
    /// If the current insert block has no terminator, emit an unconditional
    /// branch to the target block. This is a common cleanup pattern after
    /// generating code that doesn't explicitly branch.
    ///
    /// # Arguments
    /// * `target_bb` - The block to branch to if needed
    ///
    /// # Returns
    /// - `Ok(())` if the block already has a terminator or branch was emitted
    /// - `Err` if retrieving the current block fails or branch emission fails
    pub(crate) fn ensure_block_branches_to(
        &self,
        target_bb: inkwell::basic_block::BasicBlock<'ctx>,
    ) -> Result<(), CodegenError> {
        let current_block = self
            .builder
            .get_insert_block()
            .ok_or(internal_err(error_messages::ERR_NO_INSERT_BLOCK))?;

        if current_block.get_terminator().is_none() {
            self.builder
                .build_unconditional_branch(target_bb)
                .map_err(|_| llvm_err("Failed to emit branch to target block"))?;
        }
        Ok(())
    }

    /// Extract name from a Named type or return an error.
    ///
    /// # Arguments
    /// * `ty` - The type to extract the name from
    ///
    /// # Returns
    /// - `Ok(&str)` if the type is a Named type
    /// - `Err` if the type is not a Named type
    pub(crate) fn extract_named_type_name(&self, ty: &axle_ast::AxleType) -> Result<String, CodegenError> {
        match ty {
            axle_ast::AxleType::Named { name, .. } => Ok(name.clone()),
            _ => Err(internal_err(error_messages::ERR_FIELD_ACCESS_REQUIRES_NAMED)),
        }
    }

    /// Retrieve a runtime function by key from the runtime functions map.
    ///
    /// Consolidates the pattern `runtime_fns.get(key).copied().ok_or(...)` into
    /// a single lookup with standardized error handling.
    ///
    /// # Arguments
    /// * `fn_key` - The key identifying the runtime function (e.g., `fn_name::MALLOC`)
    ///
    /// # Returns
    /// - `Ok(FunctionValue)` if the function is declared
    /// - `Err(CodegenError::Internal)` if the function is not found
    pub(crate) fn get_runtime_function(
        &self,
        fn_key: &str,
    ) -> Result<inkwell::values::FunctionValue<'ctx>, CodegenError> {
        self.runtime_fns
            .get(fn_key)
            .copied()
            .ok_or(internal_err(format!("{} runtime function not declared", fn_key)))
    }
}
