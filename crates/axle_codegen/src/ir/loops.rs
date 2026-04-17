//! Loop code generation.
//!
//! Handles all loop variants:
//! - while loops
//! - for loops (C-style)
//! - for-of loops (iterate array values)
//! - for-in loops (iterate array indices)
//! - for-of-range loops (iterate over ranges)
//! - for-in-range loops (iterate range indices)
//! - do-while loops
//! - for-each loops (alias to for-of)

use crate::codegen::{Codegen, LoopContext};
use crate::error::{llvm_err, CodegenError};
use crate::ir::error_messages;
use crate::ir::labels;
use axle_ast::{ExpressionKind, ForPattern};

impl<'ctx> Codegen<'ctx> {
    /// Codegen for while loops with break/continue support.
    pub fn codegen_while_loop(
        &mut self,
        condition: &axle_ast::Expression,
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        let function = self.require_current_function(error_messages::ERR_WHILE_OUTSIDE_FUNCTION)?;

        let cond_bb = self
            .context
            .append_basic_block(function, labels::WHILE_COND);
        let body_bb = self
            .context
            .append_basic_block(function, labels::WHILE_BODY);
        let exit_bb = self
            .context
            .append_basic_block(function, labels::WHILE_EXIT);

        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BRANCH_UNCONDITIONAL))?;

        // Condition block
        self.builder.position_at_end(cond_bb);
        let cond = self.codegen_expression(condition)?;
        let cond_bool = cond.into_int_value();
        self.builder
            .build_conditional_branch(cond_bool, body_bb, exit_bb)
            .map_err(|_| llvm_err(error_messages::ERR_WHILE_COND_BRANCH))?;

        // Body block with break/continue context
        self.builder.position_at_end(body_bb);
        self.loop_context.push(LoopContext {
            continue_block: cond_bb,
            break_block: exit_bb,
        });

        self.codegen_statements(&body.statements)?;

        self.loop_context.pop();

        self.ensure_block_branches_to(cond_bb)?;
        self.builder.position_at_end(exit_bb);
        Ok(())
    }

    /// Codegen for C-style for loops (init; condition; update).
    pub fn codegen_for_loop(
        &mut self,
        init: &Option<Box<axle_ast::Statement>>,
        condition: &Option<axle_ast::Expression>,
        update: &Option<axle_ast::Expression>,
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        if let Some(init_stmt) = init {
            self.codegen_statement(init_stmt)?;
        }

        let function = self.require_current_function(error_messages::ERR_FOR_OUTSIDE_FUNCTION)?;

        let cond_bb = self.context.append_basic_block(function, labels::FOR_COND);
        let body_bb = self.context.append_basic_block(function, labels::FOR_BODY);
        let update_bb = self
            .context
            .append_basic_block(function, labels::FOR_UPDATE);
        let exit_bb = self.context.append_basic_block(function, labels::FOR_EXIT);

        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BRANCH_UNCONDITIONAL))?;

        // Condition block
        self.builder.position_at_end(cond_bb);
        if let Some(cond) = condition {
            let cond_val = self.codegen_expression(cond)?;
            let cond_bool = cond_val.into_int_value();
            self.builder
                .build_conditional_branch(cond_bool, body_bb, exit_bb)
                .map_err(|_| llvm_err(error_messages::ERR_LOOP_BRANCH_COND))?;
        } else {
            self.builder
                .build_unconditional_branch(body_bb)
                .map_err(|_| llvm_err(error_messages::ERR_LOOP_BRANCH_BODY))?;
        }

        // Body block with break/continue context
        self.builder.position_at_end(body_bb);
        self.loop_context.push(LoopContext {
            continue_block: update_bb,
            break_block: exit_bb,
        });

        self.codegen_statements(&body.statements)?;

        self.loop_context.pop();

        self.ensure_block_branches_to(update_bb)?;

        // Update block
        self.builder.position_at_end(update_bb);
        if let Some(upd) = update {
            self.codegen_expression(upd)?;
        }
        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| llvm_err(error_messages::ERR_LOOP_BRANCH_COND))?;

        self.builder.position_at_end(exit_bb);
        Ok(())
    }

    /// Private helper: Codegen scaffolding for range-based loops.
    ///
    /// Consolidates the common pattern between for-of-range and for-in-range:
    /// - Create basic blocks (cond, body, update, exit)
    /// - Initialize counter to start value
    /// - Condition block: counter < end
    /// - Body block with loop context
    ///
    /// The callback `bind_loop_var` is invoked in the body block before codegen_statements.
    /// For for-of-range: binds loop variable to loaded counter value.
    /// For for-in-range: does nothing (counter is already the loop variable).
    ///
    /// If `scope_define_counter` is true, the counter alloca is scope-defined immediately
    /// after initialization (used for for-in-range where var_name IS the loop variable).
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

    /// Codegen for for-of loops (for item of collection).
    /// Transforms to: for (i64 __idx = 0; __idx < array.len; __idx++) { item = array[__idx]; body }
    /// Also handles Range expressions like `for (i of 1..10)`.
    /// Supports destructuring: `for ([x, y] of pairs)`
    pub fn codegen_for_of(
        &mut self,
        pattern: &ForPattern,
        iterable: &axle_ast::Expression,
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        // 1. `start..end` or `start..=end` → range-specialised path.
        if let Some((left, right, inclusive)) = match_range_expr(iterable) {
            let var_name = resolve_for_pattern_name(pattern);
            return self.codegen_for_of_range(&var_name, left, right, body, inclusive);
        }

        // 2. Array iteration: resolve the layout…
        let layout = self.prepare_array_iteration_layout(iterable)?;

        // 3. …stand up the counted-loop scaffolding…
        let (index_alloca, index_val, cond_bb, update_bb, exit_bb) = self
            .setup_array_loop_blocks(
                labels::FOR_OF_INDEX,
                layout.size,
                labels::FOR_OF_COND,
                labels::FOR_OF_BODY,
                labels::FOR_OF_UPDATE,
                labels::FOR_OF_EXIT,
                false, // counter is not scoped (used only for iteration).
            )?;

        // 4. …load the current element and bind it to the pattern.
        let elem_val =
            self.load_array_element_at_index(layout.base, &layout.elem_type, index_val)?;
        self.bind_for_of_loop_variable(pattern, &layout.elem_type, elem_val)?;

        // 5. Push break/continue context, emit body, pop.
        self.loop_context.push(LoopContext {
            continue_block: update_bb,
            break_block: exit_bb,
        });
        self.codegen_statements(&body.statements)?;
        self.loop_context.pop();

        // 6. Ensure the body branches to update, then emit update+exit.
        self.ensure_block_branches_to(update_bb)?;
        self.emit_counted_loop_update(index_alloca, cond_bb, update_bb, exit_bb)
    }

    /// Resolve the array base pointer, array size, and element type
    /// from the iterable expression.
    fn prepare_array_iteration_layout(
        &mut self,
        iterable: &axle_ast::Expression,
    ) -> Result<ArrayIterationLayout<'ctx>, CodegenError> {
        let base = self.codegen_iterable_base_pointer(iterable)?;
        let array_type = iterable.resolved_type.clone().ok_or_else(|| {
            CodegenError::Internal {
                message: format!(
                    "No resolved_type on for-of iterable at {:?}",
                    iterable.span
                ),
            }
        })?;
        let (elem_type, size) = decompose_array_type(&array_type)?;
        Ok(ArrayIterationLayout {
            base,
            size,
            elem_type,
        })
    }

    /// Get the array pointer to iterate over. For an identifier, that's
    /// the alloca itself (no load — we need the array storage, not the
    /// first element). For any other expression, fall back to the
    /// standard expression codegen.
    fn codegen_iterable_base_pointer(
        &mut self,
        iterable: &axle_ast::Expression,
    ) -> Result<inkwell::values::BasicValueEnum<'ctx>, CodegenError> {
        match &iterable.kind {
            ExpressionKind::Identifier(name) => {
                let ptr = self.scope.lookup_required(name, iterable.span)?;
                Ok(ptr.into())
            }
            _ => self.codegen_expression(iterable),
        }
    }

    /// Emit `GEP base, index` followed by a load — returning the element
    /// value at that index.
    ///
    /// SAFETY: `base` is a valid array of `elem_type` because it comes
    /// from the typed codegen of the for-of loop expression; the index
    /// is a counter bounded by `layout.size` (checked at the
    /// condition block). Out-of-bounds access would be a runtime error,
    /// not a codegen safety violation.
    fn load_array_element_at_index(
        &mut self,
        base: inkwell::values::BasicValueEnum<'ctx>,
        elem_type: &axle_ast::AxleType,
        index: inkwell::values::BasicValueEnum<'ctx>,
    ) -> Result<inkwell::values::BasicValueEnum<'ctx>, CodegenError> {
        let llvm_elem = self.type_mapper.map_type(elem_type)?;
        let index_int = index.into_int_value();
        let elem_ptr = unsafe {
            self.builder
                .build_gep(llvm_elem, base.into_pointer_value(), &[index_int], "elem_ptr")
                .map_err(|_| llvm_err("Failed to compute array element address"))?
        };
        self.builder
            .build_load(llvm_elem, elem_ptr, "elem_val")
            .map_err(|_| llvm_err("Failed to load array element"))
    }

    /// Bind the loaded element to the loop pattern — either a simple
    /// identifier or a destructure list.
    fn bind_for_of_loop_variable(
        &mut self,
        pattern: &ForPattern,
        elem_type: &axle_ast::AxleType,
        elem_val: inkwell::values::BasicValueEnum<'ctx>,
    ) -> Result<(), CodegenError> {
        match pattern {
            ForPattern::Identifier(name) => {
                self.bind_simple_loop_var(name, elem_type, elem_val)
            }
            ForPattern::Destructure(names) => {
                self.bind_destructured_value(elem_type, elem_val, names)
            }
        }
    }

    /// Allocate + store + scope-define for a simple `for x of …` binding.
    fn bind_simple_loop_var(
        &mut self,
        name: &str,
        elem_type: &axle_ast::AxleType,
        elem_val: inkwell::values::BasicValueEnum<'ctx>,
    ) -> Result<(), CodegenError> {
        let alloca = self.create_entry_block_alloca(name, elem_type)?;
        self.builder
            .build_store(alloca, elem_val)
            .map_err(|_| llvm_err("Failed to store loop variable"))?;
        self.scope.define(name.to_string(), alloca);
        Ok(())
    }

    /// Codegen for for-in loops (for index in collection).
    /// Handles both arrays (iterates 0 to size-1) and ranges (start to end).
    /// Supports destructuring: `for ([a, b] in pairs)`
    pub fn codegen_for_in(
        &mut self,
        pattern: &ForPattern,
        iterable: &axle_ast::Expression,
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        // For-in loops iterate indices, so destructuring is only meaningful with ranges
        // (which can destructure each integer in the range)
        let var_name = match pattern {
            ForPattern::Identifier(name) => name.clone(),
            ForPattern::Destructure(_names) => {
                // For-in with destructuring is only supported for ranges, not arrays
                // (we'd be destructuring integers, which doesn't make sense)
                return Err(CodegenError::Internal {
                    message:
                        "Destructuring in for-in array loops not supported (use for-of instead)"
                            .to_string(),
                });
            }
        };

        // Check if iterable is a Range expression (start..end)
        if let ExpressionKind::Binary { left, op, right } = &iterable.kind {
            if matches!(
                op,
                axle_ast::expression::BinaryOp::Range
                    | axle_ast::expression::BinaryOp::RangeInclusive
            ) {
                let inclusive =
                    matches!(op, axle_ast::expression::BinaryOp::RangeInclusive);
                return self.codegen_for_in_range(&var_name, left, right, body, inclusive);
            }
        }

        // Evaluate the iterable (just to check type)
        let _array = self.codegen_expression(iterable)?;

        // Get the array type from the iterable's resolved_type.
        let array_type = iterable.resolved_type.clone().ok_or_else(|| {
            CodegenError::Internal {
                message: format!(
                    "No resolved_type on for-in iterable at {:?}",
                    iterable.span
                ),
            }
        })?;

        // Extract array length
        let array_size = match &array_type {
            axle_ast::AxleType::Array { size, .. } => {
                size.ok_or_else(|| CodegenError::Internal {
                    message: error_messages::ERR_CANNOT_ITERATE_UNKNOWN_SIZE.to_string(),
                })?
            }
            _ => {
                return Err(CodegenError::Internal {
                    message: format!("For-in can only iterate over arrays, got: {:?}", array_type),
                })
            }
        };

        // Set up loop blocks and counter
        let (index_alloca, _index_val, cond_bb, update_bb, exit_bb) = self
            .setup_array_loop_blocks(
                &var_name,
                array_size,
                labels::FOR_IN_COND,
                labels::FOR_IN_BODY,
                labels::FOR_IN_UPDATE,
                labels::FOR_IN_EXIT,
                true, // counter is scoped (var_name is the loop variable)
            )?;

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

        // Emit update and exit blocks (shared with for-of)
        self.emit_counted_loop_update(index_alloca, cond_bb, update_bb, exit_bb)
    }

    /// Note on setup_array_loop_blocks: The helper already sets up loop context before returning.
    /// After the helper returns, caller should:
    /// 1. Execute the body codegen within the loop_context
    /// 2. Pop the loop_context
    /// 3. Ensure proper termination
    /// 4. Call emit_counted_loop_update

    /// Helper: Codegen for-of loop over a Range expression (start..end).
    /// Binds the loop index value directly (not array elements).
    ///
    /// `inclusive` is true for `start..=end` — in that case we bump the
    /// upper bound by 1 before handing it to the shared exclusive-range
    /// scaffolding so the last iteration covers `end` itself.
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

    /// Codegen for do-while loops.
    pub fn codegen_do_while(
        &mut self,
        body: &axle_ast::Block,
        condition: &axle_ast::Expression,
    ) -> Result<(), CodegenError> {
        let function = self.current_function.ok_or(CodegenError::Internal {
            message: error_messages::ERR_DO_WHILE_OUTSIDE_FUNCTION.to_string(),
        })?;

        let body_bb = self
            .context
            .append_basic_block(function, labels::DO_WHILE_BODY);
        let cond_bb = self
            .context
            .append_basic_block(function, labels::DO_WHILE_COND);
        let exit_bb = self
            .context
            .append_basic_block(function, labels::DO_WHILE_EXIT);

        self.builder
            .build_unconditional_branch(body_bb)
            .map_err(|_| llvm_err("Failed to branch to do-while body"))?;

        // Body block with break/continue context
        self.builder.position_at_end(body_bb);
        self.loop_context.push(LoopContext {
            continue_block: cond_bb,
            break_block: exit_bb,
        });

        self.codegen_statements(&body.statements)?;

        self.loop_context.pop();

        self.ensure_block_branches_to(cond_bb)?;

        // Condition block
        self.builder.position_at_end(cond_bb);
        let cond = self.codegen_expression(condition)?;
        let cond_bool = cond.into_int_value();
        self.builder
            .build_conditional_branch(cond_bool, body_bb, exit_bb)
            .map_err(|_| llvm_err("Failed to emit do-while condition branch"))?;

        self.builder.position_at_end(exit_bb);
        Ok(())
    }
}

/// Resolved shape of the array being iterated in a for-of loop:
/// base pointer, static size, and element type.
struct ArrayIterationLayout<'ctx> {
    base: inkwell::values::BasicValueEnum<'ctx>,
    size: u64,
    elem_type: axle_ast::AxleType,
}

/// If `expr` is a `Binary { Range | RangeInclusive }`, return
/// `Some((left, right, inclusive))` so the caller can dispatch to
/// `codegen_for_of_range`.
fn match_range_expr(
    expr: &axle_ast::Expression,
) -> Option<(&axle_ast::Expression, &axle_ast::Expression, bool)> {
    let ExpressionKind::Binary { left, op, right } = &expr.kind else {
        return None;
    };
    match op {
        axle_ast::expression::BinaryOp::Range => Some((left, right, false)),
        axle_ast::expression::BinaryOp::RangeInclusive => Some((left, right, true)),
        _ => None,
    }
}

/// Resolve the variable name a for-of loop binds to. For a
/// destructure pattern we use the placeholder label; the real bindings
/// happen in `bind_for_of_loop_variable`.
fn resolve_for_pattern_name(pattern: &ForPattern) -> String {
    match pattern {
        ForPattern::Identifier(name) => name.clone(),
        ForPattern::Destructure(_) => labels::FOR_OF_DESTRUCTURE.to_string(),
    }
}

/// Decompose an `AxleType::Array` into `(element type, size)`.
/// Errors cleanly for dynamic-size arrays and for non-array types.
fn decompose_array_type(
    ty: &axle_ast::AxleType,
) -> Result<(axle_ast::AxleType, u64), CodegenError> {
    match ty {
        axle_ast::AxleType::Array {
            element_type,
            size: Some(n),
        } => Ok(((**element_type).clone(), *n)),
        axle_ast::AxleType::Array { size: None, .. } => Err(CodegenError::Internal {
            message: error_messages::ERR_CANNOT_ITERATE_UNKNOWN_SIZE.to_string(),
        }),
        other => Err(CodegenError::Internal {
            message: format!("For-of can only iterate over arrays, got: {:?}", other),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::Block;
    use axle_common::Span;
    use inkwell::context::Context;

    #[test]
    fn test_break_outside_loop_errors() {
        let context = Box::leak(Box::new(Context::create()));
        let mut codegen = Codegen::new(context, "test");
        let result = codegen.codegen_break();
        assert!(result.is_err());
    }

    #[test]
    fn test_continue_outside_loop_errors() {
        let context = Box::leak(Box::new(Context::create()));
        let mut codegen = Codegen::new(context, "test");
        let result = codegen.codegen_continue();
        assert!(result.is_err());
    }
}
