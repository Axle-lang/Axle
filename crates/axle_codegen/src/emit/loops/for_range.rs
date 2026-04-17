//! Range-specialised for loops: `for x of start..end`, `for i in start..end`,
//! and the shared counted-loop scaffolding they both use.

use crate::codegen::{Codegen, LoopContext};
use crate::error::{CodegenError, llvm_err};
use crate::emit::{error_messages, labels};

impl<'ctx> Codegen<'ctx> {
    fn codegen_range_loop_impl<F>(
        &mut self,
        var_name: &str,
        start_i64: inkwell::values::IntValue<'ctx>,
        end_i64: inkwell::values::IntValue<'ctx>,
        body: &axle_ast::Block,
        cond_label: &str,
        body_label: &str,
        update_label: &str,
        exit_label: &str,
        scope_define_counter: bool,
        bind_loop_var: F,
    ) -> Result<(), CodegenError>
    where
        F: FnOnce(&mut Self, inkwell::values::IntValue<'ctx>) -> Result<(), CodegenError>,
    {
        let function = self.current_function.ok_or(CodegenError::Internal {
            message: error_messages::ERR_RANGE_LOOP_OUTSIDE_FUNCTION.to_string(),
        })?;

        // Create basic blocks
        let cond_bb = self.context.append_basic_block(function, cond_label);
        let body_bb = self.context.append_basic_block(function, body_label);
        let update_bb = self.context.append_basic_block(function, update_label);
        let exit_bb = self.context.append_basic_block(function, exit_label);

        // Initialize loop counter to start
        let index_alloca = self.create_entry_block_alloca(var_name, &axle_ast::AxleType::I64)?;
        self.builder
            .build_store(index_alloca, start_i64)
            .map_err(|_| llvm_err(error_messages::ERR_LOOP_COUNTER_INIT))?;

        // If this is for-in-range, the counter is the loop variable itself
        if scope_define_counter {
            self.scope.define(var_name.to_string(), index_alloca);
        }

        // Branch to condition check
        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BRANCH_UNCONDITIONAL))?;

        // Condition block: counter < end
        self.builder.position_at_end(cond_bb);
        let index_val = self
            .builder
            .build_load(self.context.i64_type(), index_alloca, labels::INDEX_VAL)
            .map_err(|_| llvm_err(error_messages::ERR_LOOP_COUNTER_LOAD))?;
        let cond = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::SLT,
                index_val.into_int_value(),
                end_i64,
                cond_label,
            )
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BUILD_CONDITION))?;
        self.builder
            .build_conditional_branch(cond, body_bb, exit_bb)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BRANCH_CONDITIONAL))?;

        // Body block
        self.builder.position_at_end(body_bb);

        // Allow caller to bind loop variable
        bind_loop_var(self, index_val.into_int_value())?;

        // Set up loop context for break/continue
        self.loop_context.push(LoopContext {
            continue_block: update_bb,
            break_block: exit_bb,
        });

        // Codegen body statements
        self.codegen_statements(&body.statements)?;

        self.loop_context.pop();

        // Ensure body block branches to update block if not already terminated
        self.ensure_block_branches_to(update_bb)?;

        // Emit update and exit blocks
        self.emit_counted_loop_update(index_alloca, cond_bb, update_bb, exit_bb)
    }

    /// Transforms to: for (i64 __idx = 0; __idx < array.len; __idx++) { item = array[__idx]; body }
    /// Also handles Range expressions like `for (i of 1..10)`.
    /// Supports destructuring: `for ([x, y] of pairs)`
    pub fn codegen_for_of_range(
        &mut self,
        var_name: &str,
        start_expr: &axle_ast::Expression,
        end_expr: &axle_ast::Expression,
        body: &axle_ast::Block,
        inclusive: bool,
    ) -> Result<(), CodegenError> {
        // Codegen start and end expressions and cast to i64
        let start_val = self.codegen_expression(start_expr)?;
        let end_val = self.codegen_expression(end_expr)?;

        let i64_type = self.context.i64_type();
        let start_i64 = self
            .builder
            .build_int_cast(start_val.into_int_value(), i64_type, labels::START_I64)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_CAST_RANGE_START_I64))?;
        let end_i64 = self
            .builder
            .build_int_cast(end_val.into_int_value(), i64_type, labels::END_I64)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_CAST_RANGE_END_I64))?;
        let end_i64 = if inclusive {
            let one = i64_type.const_int(1, false);
            self.builder
                .build_int_add(end_i64, one, "range_incl_end")
                .map_err(|_| llvm_err("Failed to bump inclusive range end"))?
        } else {
            end_i64
        };

        // Use shared range loop scaffolding, binding loop var to counter value
        // scope_define_counter=false: counter is internal, var_name is bound in body
        self.codegen_range_loop_impl(
            labels::FOR_OF_RANGE_INDEX,
            start_i64,
            end_i64,
            body,
            labels::FOR_OF_RANGE_COND,
            labels::FOR_OF_RANGE_BODY,
            labels::FOR_OF_RANGE_UPDATE,
            labels::FOR_OF_RANGE_EXIT,
            false,
            |codegen, index_val| {
                // Bind loop variable to current index value
                let var_alloca =
                    codegen.create_entry_block_alloca(var_name, &axle_ast::AxleType::I64)?;
                codegen
                    .builder
                    .build_store(var_alloca, index_val)
                    .map_err(|_| llvm_err(error_messages::ERR_FAILED_STORE_VARIABLE))?;
                codegen.scope.define(var_name.to_string(), var_alloca);
                Ok(())
            },
        )
    }

    /// Helper: Codegen for-in loop over a Range expression (start..end).
    ///
    /// `inclusive` handles `start..=end` by bumping the upper bound
    /// before delegating to the shared exclusive scaffolding.
    pub fn codegen_for_in_range(
        &mut self,
        var_name: &str,
        start_expr: &axle_ast::Expression,
        end_expr: &axle_ast::Expression,
        body: &axle_ast::Block,
        inclusive: bool,
    ) -> Result<(), CodegenError> {
        // Codegen start and end expressions and cast to i64
        let start_val = self.codegen_expression(start_expr)?;
        let end_val = self.codegen_expression(end_expr)?;

        let i64_type = self.context.i64_type();
        let start_i64 = self
            .builder
            .build_int_cast(start_val.into_int_value(), i64_type, labels::START_I64)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_CAST_RANGE_START_I64))?;
        let end_i64 = self
            .builder
            .build_int_cast(end_val.into_int_value(), i64_type, labels::END_I64)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_CAST_RANGE_END_I64))?;
        let end_i64 = if inclusive {
            let one = i64_type.const_int(1, false);
            self.builder
                .build_int_add(end_i64, one, "range_incl_end")
                .map_err(|_| llvm_err("Failed to bump inclusive range end"))?
        } else {
            end_i64
        };

        // Use shared range loop scaffolding
        // scope_define_counter=true: counter is the loop variable itself (var_name)
        self.codegen_range_loop_impl(
            var_name,
            start_i64,
            end_i64,
            body,
            labels::FOR_RANGE_COND,
            labels::FOR_RANGE_BODY,
            labels::FOR_RANGE_UPDATE,
            labels::FOR_RANGE_EXIT,
            true,
            |_codegen, _index_val| {
                // For-in: counter is already the loop variable (bound at init by helper)
                // Nothing to do here
                Ok(())
            },
        )
    }

}
