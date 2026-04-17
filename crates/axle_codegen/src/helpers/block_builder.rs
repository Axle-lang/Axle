//! Basic-block primitives for counted loops.
//!
//! These are generic building blocks — not specific to any particular
//! loop kind (for-c, for-of, for-in). They used to live inside
//! `ir/loops.rs` but that module had accrued both loop emission and
//! BB plumbing; separating them makes both sides easier to read.

use crate::codegen::Codegen;
use crate::error::{CodegenError, llvm_err};
use crate::emit::{error_messages, labels};

impl<'ctx> Codegen<'ctx> {
    /// Create the `cond`/`body`/`update`/`exit` basic-block skeleton for a
    /// counted loop (`for i in 0..size`) and position the builder in the
    /// body block.
    ///
    /// Returns:
    /// - `index_alloca` — the counter's storage (type `i64`)
    /// - `index_val` — the `i64` value loaded inside the condition block
    ///   (the comparison to `array_size` has already been emitted)
    /// - `cond_bb` / `update_bb` / `exit_bb` — blocks for the caller to
    ///   route break/continue and post-body increment
    ///
    /// If `scope_define_counter` is true, the counter is scope-defined
    /// immediately under `counter_name`.
    pub(crate) fn setup_array_loop_blocks(
        &mut self,
        counter_name: &str,
        array_size: u64,
        cond_label: &str,
        body_label: &str,
        update_label: &str,
        exit_label: &str,
        scope_define_counter: bool,
    ) -> Result<
        (
            inkwell::values::PointerValue<'ctx>,
            inkwell::values::BasicValueEnum<'ctx>,
            inkwell::basic_block::BasicBlock<'ctx>,
            inkwell::basic_block::BasicBlock<'ctx>,
            inkwell::basic_block::BasicBlock<'ctx>,
        ),
        CodegenError,
    > {
        let function = self.current_function.ok_or(CodegenError::Internal {
            message: error_messages::ERR_ARRAY_LOOP_OUTSIDE_FUNCTION.to_string(),
        })?;

        // Create basic blocks.
        let cond_bb = self.context.append_basic_block(function, cond_label);
        let body_bb = self.context.append_basic_block(function, body_label);
        let update_bb = self.context.append_basic_block(function, update_label);
        let exit_bb = self.context.append_basic_block(function, exit_label);

        // Initialize loop counter to 0.
        let index_alloca =
            self.create_entry_block_alloca(counter_name, &axle_ast::AxleType::I64)?;
        let zero = self.context.i64_type().const_int(0, false);
        self.builder
            .build_store(index_alloca, zero)
            .map_err(|_| llvm_err(error_messages::ERR_LOOP_COUNTER_INIT))?;

        if scope_define_counter {
            self.scope.define(counter_name.to_string(), index_alloca);
        }

        // Branch to condition check.
        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BRANCH_UNCONDITIONAL))?;

        // Condition block: counter < array_size.
        self.builder.position_at_end(cond_bb);
        let index_val = self
            .builder
            .build_load(self.context.i64_type(), index_alloca, labels::INDEX_VAL)
            .map_err(|_| llvm_err(error_messages::ERR_LOOP_COUNTER_LOAD))?;
        let size_val = self.context.i64_type().const_int(array_size, false);
        let cond = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::SLT,
                index_val.into_int_value(),
                size_val,
                cond_label,
            )
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BUILD_CONDITION))?;
        self.builder
            .build_conditional_branch(cond, body_bb, exit_bb)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BRANCH_CONDITIONAL))?;

        // Position builder in body block.
        self.builder.position_at_end(body_bb);

        Ok((index_alloca, index_val, cond_bb, update_bb, exit_bb))
    }

    /// Emit a counted loop's `update` → `cond` back-edge and position the
    /// builder at `exit_bb`.
    ///
    /// Must be called after the body block is fully generated (i.e. the
    /// caller has already branched from body → update via break/continue
    /// or fallthrough).
    pub(crate) fn emit_counted_loop_update(
        &mut self,
        index_alloca: inkwell::values::PointerValue<'ctx>,
        cond_bb: inkwell::basic_block::BasicBlock<'ctx>,
        update_bb: inkwell::basic_block::BasicBlock<'ctx>,
        exit_bb: inkwell::basic_block::BasicBlock<'ctx>,
    ) -> Result<(), CodegenError> {
        // Update block: increment __index.
        self.builder.position_at_end(update_bb);
        let index_val = self
            .builder
            .build_load(self.context.i64_type(), index_alloca, labels::INDEX_VAL)
            .map_err(|_| llvm_err(error_messages::ERR_LOOP_COUNTER_LOAD))?;
        let one = self.context.i64_type().const_int(1, false);
        let incremented = self
            .builder
            .build_int_add(index_val.into_int_value(), one, labels::INDEX_INC)
            .map_err(|_| llvm_err(error_messages::ERR_INT_ADD))?;
        self.builder
            .build_store(index_alloca, incremented)
            .map_err(|_| llvm_err(error_messages::ERR_LOOP_COUNTER_STORE))?;

        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| llvm_err(error_messages::ERR_LOOP_BRANCH_COND))?;

        // Exit block.
        self.builder.position_at_end(exit_bb);
        Ok(())
    }
}
