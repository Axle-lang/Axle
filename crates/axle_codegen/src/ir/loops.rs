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
use crate::ir::labels;
use crate::ir::error_messages;
use axle_ast::{ExpressionKind, ForPattern};
use axle_common::NodeKey;

impl<'ctx> Codegen<'ctx> {
    /// Codegen for while loops with break/continue support.
    pub fn codegen_while_loop(
        &mut self,
        condition: &axle_ast::Expression,
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        let function = self.current_function.ok_or(CodegenError::Internal {
            message: error_messages::ERR_WHILE_OUTSIDE_FUNCTION.to_string(),
        })?;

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
            .map_err(|_| llvm_err("Failed to emit loop condition branch"))?;

        // Body block with break/continue context
        self.builder.position_at_end(body_bb);
        self.loop_context.push(LoopContext {
            continue_block: cond_bb,
            break_block: exit_bb,
        });

        for s in &body.statements {
            self.codegen_statement(s)?;
        }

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

        let function = self.current_function.ok_or(CodegenError::Internal {
            message: error_messages::ERR_FOR_OUTSIDE_FUNCTION.to_string(),
        })?;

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

        for s in &body.statements {
            self.codegen_statement(s)?;
        }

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

    /// Helper to emit a counted loop's update and exit blocks.
    ///
    /// Handles:
    /// - Loading and incrementing the counter
    /// - Branching back to condition block
    /// - Positioning builder at exit block
    ///
    /// Must be called after body block code is generated and branches are finalized.
    pub fn emit_counted_loop_update(
        &mut self,
        index_alloca: inkwell::values::PointerValue<'ctx>,
        cond_bb: inkwell::basic_block::BasicBlock<'ctx>,
        update_bb: inkwell::basic_block::BasicBlock<'ctx>,
        exit_bb: inkwell::basic_block::BasicBlock<'ctx>,
    ) -> Result<(), CodegenError> {
        // Update block: increment __index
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

        // Exit block
        self.builder.position_at_end(exit_bb);
        Ok(())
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
        // Check for destructuring pattern first
        let is_destructure = matches!(pattern, ForPattern::Destructure(_));
        let var_name = match pattern {
            ForPattern::Identifier(name) => name.clone(),
            ForPattern::Destructure(_) => labels::FOR_OF_DESTRUCTURE.to_string(),
        };

        // Check if iterable is a Range expression (start..end)
        if let ExpressionKind::Binary { left, op, right } = &iterable.kind {
            if matches!(
                op,
                axle_ast::expression::BinaryOp::Range
                    | axle_ast::expression::BinaryOp::RangeInclusive
            ) {
                return self.codegen_for_of_range(&var_name, left, right, body);
            }
        }

        // Evaluate the iterable (array)
        let array = self.codegen_expression(iterable)?;

        // Get the array type from the expression's span in type_map
        let array_type = self
            .type_map
            .get(&NodeKey::new(iterable.span.start))
            .cloned()
            .ok_or_else(|| CodegenError::Internal {
                message: format!(
                    "No type recorded for for-of iterable at {:?}",
                    iterable.span
                ),
            })?;

        // Extract array length and element type
        let (elem_type, array_size) = match &array_type {
            axle_ast::AxleType::Array { element_type, size } => {
                let len = size.ok_or_else(|| CodegenError::Internal {
                    message: error_messages::ERR_CANNOT_ITERATE_UNKNOWN_SIZE.to_string(),
                })?;
                (element_type.as_ref().clone(), len)
            }
            _ => {
                return Err(CodegenError::Internal {
                    message: format!("For-of can only iterate over arrays, got: {:?}", array_type),
                })
            }
        };

        let function = self.current_function.ok_or(CodegenError::Internal {
            message: error_messages::ERR_FOR_OF_OUTSIDE_FUNCTION.to_string(),
        })?;

        // Create basic blocks
        let cond_bb = self
            .context
            .append_basic_block(function, labels::FOR_OF_COND);
        let body_bb = self
            .context
            .append_basic_block(function, labels::FOR_OF_BODY);
        let update_bb = self
            .context
            .append_basic_block(function, labels::FOR_OF_UPDATE);
        let exit_bb = self
            .context
            .append_basic_block(function, labels::FOR_OF_EXIT);

        // Initialize loop counter to 0
        let index_alloca =
            self.create_entry_block_alloca(labels::FOR_OF_INDEX, &axle_ast::AxleType::I64)?;
        let zero = self.context.i64_type().const_int(0, false);
        self.builder
            .build_store(index_alloca, zero)
            .map_err(|_| llvm_err(error_messages::ERR_LOOP_COUNTER_INIT))?;

        // Branch to condition check
        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BRANCH_UNCONDITIONAL))?;

        // Condition block: __index < array_size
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
                labels::FOR_OF_COND,
            )
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BUILD_CONDITION))?;
        self.builder
            .build_conditional_branch(cond, body_bb, exit_bb)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BRANCH_CONDITIONAL))?;

        // Body block
        self.builder.position_at_end(body_bb);

        // Load current element: array[__index]
        let index_for_gep = index_val.into_int_value();
        // SAFETY: `array` pointer is guaranteed to be a valid array of `elem_type` because
        // it comes from the typed codegen of the for-of loop expression. The index is a loop
        // counter starting at 0 and bounded by array_size (checked above). Out-of-bounds access
        // is a runtime error, not a codegen safety violation.
        let elem_ptr = unsafe {
            self.builder
                .build_gep(
                    self.type_mapper.map_type(&elem_type)?,
                    array.into_pointer_value(),
                    &[index_for_gep],
                    "elem_ptr",
                )
                .map_err(|_| llvm_err("Failed to compute array element address"))?
        };
        let elem_val = self
            .builder
            .build_load(self.type_mapper.map_type(&elem_type)?, elem_ptr, &var_name)
            .map_err(|_| llvm_err("Failed to load array element"))?;

        // Handle destructuring or simple binding
        if is_destructure {
            if let ForPattern::Destructure(names) = pattern {
                // Bind each destructured element
                self.bind_destructured_value(&elem_type, elem_val, names)?;
            }
        } else {
            // Simple identifier binding
            let var_alloca = self.create_entry_block_alloca(&var_name, &elem_type)?;
            self.builder
                .build_store(var_alloca, elem_val)
                .map_err(|_| llvm_err("Failed to store loop variable"))?;
            self.scope.define(var_name.clone(), var_alloca);
        }

        // Set up loop context for break/continue
        self.loop_context.push(LoopContext {
            continue_block: update_bb,
            break_block: exit_bb,
        });

        // Codegen body statements
        for stmt in &body.statements {
            self.codegen_statement(stmt)?;
        }

        self.loop_context.pop();

        // Ensure body block branches to update block if not already terminated
        self.ensure_block_branches_to(update_bb)?;

        // Emit update and exit blocks (shared with for-in)
        self.emit_counted_loop_update(index_alloca, cond_bb, update_bb, exit_bb)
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
                return self.codegen_for_in_range(&var_name, left, right, body);
            }
        }

        // Evaluate the iterable (just to check type)
        let _array = self.codegen_expression(iterable)?;

        // Get the array type from the expression's span in type_map
        let array_type = self
            .type_map
            .get(&NodeKey::new(iterable.span.start))
            .cloned()
            .ok_or_else(|| CodegenError::Internal {
                message: format!(
                    "No type recorded for for-in iterable at {:?}",
                    iterable.span
                ),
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

        let function = self.current_function.ok_or(CodegenError::Internal {
            message: error_messages::ERR_FOR_IN_OUTSIDE_FUNCTION.to_string(),
        })?;

        // Create basic blocks
        let cond_bb = self
            .context
            .append_basic_block(function, labels::FOR_IN_COND);
        let body_bb = self
            .context
            .append_basic_block(function, labels::FOR_IN_BODY);
        let update_bb = self
            .context
            .append_basic_block(function, labels::FOR_IN_UPDATE);
        let exit_bb = self
            .context
            .append_basic_block(function, labels::FOR_IN_EXIT);

        // Initialize loop counter to 0
        let index_alloca = self.create_entry_block_alloca(&var_name, &axle_ast::AxleType::I64)?;
        let zero = self.context.i64_type().const_int(0, false);
        self.builder
            .build_store(index_alloca, zero)
            .map_err(|_| llvm_err(error_messages::ERR_LOOP_COUNTER_INIT))?;
        self.scope.define(var_name.clone(), index_alloca);

        // Branch to condition check
        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BRANCH_UNCONDITIONAL))?;

        // Condition block: __index < array_size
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
                labels::FOR_IN_COND,
            )
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BUILD_CONDITION))?;
        self.builder
            .build_conditional_branch(cond, body_bb, exit_bb)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BRANCH_CONDITIONAL))?;

        // Body block
        self.builder.position_at_end(body_bb);

        // Set up loop context for break/continue
        self.loop_context.push(LoopContext {
            continue_block: update_bb,
            break_block: exit_bb,
        });

        // Codegen body statements
        for stmt in &body.statements {
            self.codegen_statement(stmt)?;
        }

        self.loop_context.pop();

        // Ensure body block branches to update block if not already terminated
        self.ensure_block_branches_to(update_bb)?;

        // Emit update and exit blocks (shared with for-of)
        self.emit_counted_loop_update(index_alloca, cond_bb, update_bb, exit_bb)
    }

    /// Helper: Codegen for-of loop over a Range expression (start..end).
    /// Binds the loop index value directly (not array elements).
    pub fn codegen_for_of_range(
        &mut self,
        var_name: &str,
        start_expr: &axle_ast::Expression,
        end_expr: &axle_ast::Expression,
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        // Codegen start and end expressions and cast to i64
        let start_val = self.codegen_expression(start_expr)?;
        let end_val = self.codegen_expression(end_expr)?;

        let i64_type = self.context.i64_type();
        let start_i64 = self
            .builder
            .build_int_cast(start_val.into_int_value(), i64_type, "start_i64")
            .map_err(|_| llvm_err("Failed to cast range start to i64"))?;
        let end_i64 = self
            .builder
            .build_int_cast(end_val.into_int_value(), i64_type, "end_i64")
            .map_err(|_| llvm_err("Failed to cast range end to i64"))?;

        let function = self.current_function.ok_or(CodegenError::Internal {
            message: error_messages::ERR_FOR_OF_RANGE_OUTSIDE_FUNCTION.to_string(),
        })?;

        // Create basic blocks
        let cond_bb = self
            .context
            .append_basic_block(function, labels::FOR_OF_RANGE_COND);
        let body_bb = self
            .context
            .append_basic_block(function, labels::FOR_OF_RANGE_BODY);
        let update_bb = self
            .context
            .append_basic_block(function, labels::FOR_OF_RANGE_UPDATE);
        let exit_bb = self
            .context
            .append_basic_block(function, labels::FOR_OF_RANGE_EXIT);

        // Initialize loop counter to start
        let index_alloca =
            self.create_entry_block_alloca(labels::FOR_OF_RANGE_INDEX, &axle_ast::AxleType::I64)?;
        self.builder
            .build_store(index_alloca, start_i64)
            .map_err(|_| llvm_err("Failed to initialize for-of range counter"))?;

        // Branch to condition check
        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| llvm_err("Failed to branch to for-of range condition"))?;

        // Condition block: __index < end
        self.builder.position_at_end(cond_bb);
        let index_val = self
            .builder
            .build_load(self.context.i64_type(), index_alloca, labels::INDEX_VAL)
            .map_err(|_| llvm_err("Failed to load for-of range counter"))?;
        let cond = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::SLT,
                index_val.into_int_value(),
                end_i64,
                labels::FOR_OF_RANGE_COND,
            )
            .map_err(|_| llvm_err("Failed to build for-of range condition"))?;
        self.builder
            .build_conditional_branch(cond, body_bb, exit_bb)
            .map_err(|_| llvm_err("Failed to branch on for-of range condition"))?;

        // Body block
        self.builder.position_at_end(body_bb);

        // Bind loop variable to current index value
        let var_alloca = self.create_entry_block_alloca(var_name, &axle_ast::AxleType::I64)?;
        self.builder
            .build_store(var_alloca, index_val)
            .map_err(|_| llvm_err("Failed to store loop variable"))?;
        self.scope.define(var_name.to_string(), var_alloca);

        // Set up loop context for break/continue
        self.loop_context.push(LoopContext {
            continue_block: update_bb,
            break_block: exit_bb,
        });

        // Codegen body statements
        for stmt in &body.statements {
            self.codegen_statement(stmt)?;
        }

        self.loop_context.pop();

        // Ensure body block branches to update block if not already terminated
        self.ensure_block_branches_to(update_bb)?;

        // Emit update and exit blocks
        self.emit_counted_loop_update(index_alloca, cond_bb, update_bb, exit_bb)
    }

    /// Helper: Codegen for-in loop over a Range expression (start..end).
    pub fn codegen_for_in_range(
        &mut self,
        var_name: &str,
        start_expr: &axle_ast::Expression,
        end_expr: &axle_ast::Expression,
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        // Codegen start and end expressions and cast to i64
        let start_val = self.codegen_expression(start_expr)?;
        let end_val = self.codegen_expression(end_expr)?;

        let i64_type = self.context.i64_type();
        let start_i64 = self
            .builder
            .build_int_cast(start_val.into_int_value(), i64_type, "start_i64")
            .map_err(|_| llvm_err("Failed to cast range start to i64"))?;
        let end_i64 = self
            .builder
            .build_int_cast(end_val.into_int_value(), i64_type, "end_i64")
            .map_err(|_| llvm_err("Failed to cast range end to i64"))?;

        let function = self.current_function.ok_or(CodegenError::Internal {
            message: error_messages::ERR_FOR_IN_RANGE_OUTSIDE_FUNCTION.to_string(),
        })?;

        // Create basic blocks
        let cond_bb = self
            .context
            .append_basic_block(function, labels::FOR_RANGE_COND);
        let body_bb = self
            .context
            .append_basic_block(function, labels::FOR_RANGE_BODY);
        let update_bb = self
            .context
            .append_basic_block(function, labels::FOR_RANGE_UPDATE);
        let exit_bb = self
            .context
            .append_basic_block(function, labels::FOR_RANGE_EXIT);

        // Initialize loop counter to start
        let index_alloca = self.create_entry_block_alloca(var_name, &axle_ast::AxleType::I64)?;
        self.builder
            .build_store(index_alloca, start_i64)
            .map_err(|_| llvm_err("Failed to initialize range loop counter"))?;
        self.scope.define(var_name.to_string(), index_alloca);

        // Branch to condition check
        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| llvm_err("Failed to branch to range loop condition"))?;

        // Condition block: __index < end
        self.builder.position_at_end(cond_bb);
        let index_val = self
            .builder
            .build_load(self.context.i64_type(), index_alloca, labels::INDEX_VAL)
            .map_err(|_| llvm_err("Failed to load range loop counter"))?;
        let cond = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::SLT,
                index_val.into_int_value(),
                end_i64,
                labels::FOR_RANGE_COND,
            )
            .map_err(|_| llvm_err("Failed to build range loop condition"))?;
        self.builder
            .build_conditional_branch(cond, body_bb, exit_bb)
            .map_err(|_| llvm_err("Failed to branch on range condition"))?;

        // Body block
        self.builder.position_at_end(body_bb);

        // Set up loop context for break/continue
        self.loop_context.push(LoopContext {
            continue_block: update_bb,
            break_block: exit_bb,
        });

        // Codegen body statements
        for stmt in &body.statements {
            self.codegen_statement(stmt)?;
        }

        self.loop_context.pop();

        // Ensure body block branches to update block if not already terminated
        self.ensure_block_branches_to(update_bb)?;

        // Emit update and exit blocks
        self.emit_counted_loop_update(index_alloca, cond_bb, update_bb, exit_bb)
    }

    /// Codegen for for-each loops (iterate over collection values).
    /// For-each is semantically equivalent to for-of in Axle (iterates over values, not indices).
    pub fn codegen_for_each(
        &mut self,
        variable: &str,
        iterable: &axle_ast::Expression,
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        // For-each iterates over collection values (same as for-of).
        // Delegates to for-of with the variable name as the pattern.
        self.codegen_for_of(
            &ForPattern::Identifier(variable.to_string()),
            iterable,
            body,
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

        for s in &body.statements {
            self.codegen_statement(s)?;
        }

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
