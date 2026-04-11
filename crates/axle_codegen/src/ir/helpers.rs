//! Shared helper functions for IR generation.
//!
//! Contains reusable logic for block management, GEP calculations, and other
//! common LLVM IR generation patterns.

use crate::codegen::Codegen;
use crate::error::{internal_err, llvm_err, CodegenError};
use crate::ir::error_messages;
use axle_ast::Statement;
use axle_common::abi::fn_name;
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, PointerValue};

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
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_EMIT_BRANCH_TARGET))?;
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

    /// Require current function context, or return a contextual error.
    ///
    /// Used throughout the codegen to enforce that certain operations (loops,
    /// control flow) can only be performed inside a function body.
    ///
    /// # Arguments
    /// * `context` - Error message explaining what operation failed
    ///
    /// # Returns
    /// - `Ok(FunctionValue)` if we're currently inside a function
    /// - `Err` if no current function is set
    pub(crate) fn require_current_function(
        &self,
        context: &str,
    ) -> Result<inkwell::values::FunctionValue<'ctx>, CodegenError> {
        self.current_function
            .ok_or_else(|| internal_err(context))
    }

    /// Codegen all statements in a block without managing scope.
    ///
    /// Convenience helper to reduce boilerplate for the common pattern:
    /// `for stmt in &stmts { self.codegen_statement(stmt)?; }`
    ///
    /// # Arguments
    /// * `stmts` - The statements to codegen
    ///
    /// # Returns
    /// - `Ok(())` if all statements were codegenned successfully
    /// - `Err` if any statement fails
    pub(crate) fn codegen_statements(
        &mut self,
        stmts: &[Statement],
    ) -> Result<(), CodegenError> {
        for stmt in stmts {
            self.codegen_statement(stmt)?;
        }
        Ok(())
    }

    /// Call a runtime function and extract the return value.
    ///
    /// Consolidates the pattern `get_runtime_function + build_call + try_as_basic_value`.
    /// This is used when we expect a function to return a value (not void).
    ///
    /// # Arguments
    /// * `fn_key` - The key identifying the runtime function
    /// * `args` - Arguments to pass to the function
    /// * `call_label` - Label for the call instruction
    /// * `error_msg` - Error message if the call fails
    ///
    /// # Returns
    /// - `Ok(BasicValueEnum)` with the function's return value
    /// - `Err` if the function call fails or returns void
    pub(crate) fn call_runtime_fn_returning_value(
        &mut self,
        fn_key: &str,
        args: &[BasicMetadataValueEnum<'ctx>],
        call_label: &str,
        error_msg: &str,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let func = self.get_runtime_function(fn_key)?;
        self.builder
            .build_call(func, args, call_label)
            .map_err(|_| llvm_err(error_msg))?
            .try_as_basic_value()
            .left()
            .ok_or_else(|| internal_err(format!("{} returned void unexpectedly", fn_key)))
    }

    /// Emit a free() call for a pointer value.
    ///
    /// Used by both direct `codegen_free` and deferred cleanup in `emit_defers`.
    /// This helper consolidates the LLVM IR emission for freeing memory.
    ///
    /// # Arguments
    /// * `ptr` - Pointer to free
    /// * `call_label` - Label for the call instruction
    /// * `err_msg` - Error message if the call fails
    ///
    /// # Returns
    /// - `Ok(())` if the free call was emitted successfully
    /// - `Err` if the free call fails
    pub(crate) fn emit_free_ptr(
        &mut self,
        ptr: PointerValue<'ctx>,
        call_label: &str,
        err_msg: &str,
    ) -> Result<(), CodegenError> {
        let free_fn = self.get_runtime_function(fn_name::FREE)?;
        self.builder
            .build_call(free_fn, &[ptr.into()], call_label)
            .map_err(|_| llvm_err(err_msg))?;
        Ok(())
    }
}
