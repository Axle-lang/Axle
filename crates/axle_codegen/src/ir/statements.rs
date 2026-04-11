//! Statement code generation.
//!
//! Converts AST statements to LLVM IR, including:
//! - Variable declarations (alloca + optional initialization)
//! - Control flow (if, while, for, break, continue)
//! - Deferred cleanup (defer)
//! - Block scoping with proper scope frame management

use crate::codegen::{Codegen, DeferAction, LoopContext};
use crate::error::CodegenError;
use axle_ast::{ExpressionKind, Statement, StatementKind};
use axle_common::abi::fn_name;
use axle_common::NodeKey;
use inkwell::values::BasicValueEnum;

impl<'ctx> Codegen<'ctx> {
    /// Generate LLVM code for a statement.
    pub fn codegen_statement(&mut self, stmt: &Statement) -> Result<(), CodegenError> {
        match &stmt.kind {
            StatementKind::VariableDecl(v) => self.codegen_variable_decl(v),

            StatementKind::Expression(expr) => {
                // Expression statements may be void (e.g., function calls that don't return)
                // We still try to codegen them for their side effects
                match self.codegen_expression(expr) {
                    Ok(_) => Ok(()),
                    Err(CodegenError::LlvmError { message })
                        if message.contains("void but value expected") =>
                    {
                        // This is a void function call in expression statement context
                        // which is valid - emit the call without a return value
                        if let ExpressionKind::FunctionCall { callee, args, .. } = &expr.kind {
                            if let ExpressionKind::Identifier(name) = &callee.kind {
                                let function = self
                                    .functions
                                    .get(name)
                                    .copied()
                                    .or_else(|| self.runtime_fns.get(name).copied())
                                    .ok_or(CodegenError::UndefinedFunction {
                                        function_name: name.clone(),
                                        span: expr.span,
                                    })?;
                                let arg_values: Result<Vec<_>, _> = args
                                    .iter()
                                    .map(|a| self.codegen_expression(a).map(|v| v.into()))
                                    .collect();
                                let arg_values = arg_values?;
                                self.builder
                                    .build_call(function, &arg_values, "call")
                                    .map_err(|_| CodegenError::LlvmError {
                                        message: "Failed to emit void function call".to_string(),
                                    })?;
                                Ok(())
                            } else {
                                Err(CodegenError::Internal {
                                    message: "Only direct function calls supported".to_string(),
                                })
                            }
                        } else {
                            Err(CodegenError::LlvmError { message })
                        }
                    }
                    Err(e) => Err(e),
                }
            }

            StatementKind::Return(expr) => self.codegen_return(expr),

            StatementKind::If {
                condition,
                then_block,
                else_block,
                else_if,
            } => self.codegen_if_statement(condition, then_block, else_block, else_if),

            StatementKind::While { condition, body } => self.codegen_while_loop(condition, body),

            StatementKind::ForLoop {
                init,
                condition,
                update,
                body,
            } => self.codegen_for_loop(init, condition, update, body),

            StatementKind::ForOf {
                pattern,
                iterable,
                body,
            } => self.codegen_for_of(pattern, iterable, body),

            StatementKind::ForIn {
                pattern,
                iterable,
                body,
            } => self.codegen_for_in(pattern, iterable, body),

            StatementKind::DoWhile { body, condition } => self.codegen_do_while(body, condition),

            StatementKind::Block(block) => self.codegen_block(block),

            StatementKind::Break => self.codegen_break(),

            StatementKind::Continue => self.codegen_continue(),

            StatementKind::Defer(deferred_stmt) => self.codegen_defer(deferred_stmt),

            StatementKind::Free(expr) => self.codegen_free(expr),

            // Out of MVP scope
            StatementKind::Switch {
                value,
                cases,
                default,
            } => self.codegen_switch(value, cases, default),
            StatementKind::Match { value, arms } => {
                self.codegen_match(value, arms)?;
                Ok(())
            }
            StatementKind::Throw(expr) => self.codegen_throw(expr),
            StatementKind::TryCatch { try_block, catches } => {
                self.codegen_try_catch(try_block, catches)
            }
            StatementKind::TryResources { resources, body } => {
                self.codegen_try_resources(resources, body)
            }
            StatementKind::Synchronized { lock, body } => {
                if let Some(lock_expr) = lock {
                    self.codegen_synchronized(lock_expr, body)
                } else {
                    // No explicit lock, just execute body
                    self.codegen_block(body)?;
                    Ok(())
                }
            }
            StatementKind::Unset(name) => self.codegen_unset_stmt(name, stmt.span),
            StatementKind::Declaration(decl) => self.codegen_nested_declaration(decl),
            StatementKind::SuperCall { args } => self.codegen_super_call(args, stmt.span),
        }
    }

    /// Generate code for a return statement.
    fn codegen_return(&mut self, expr: &Option<axle_ast::Expression>) -> Result<(), CodegenError> {
        if let Some(e) = expr {
            let val = self.codegen_expression(e)?;
            self.builder
                .build_return(Some(&val))
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build return with value".to_string(),
                })?;
        } else {
            self.builder
                .build_return(None)
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build void return".to_string(),
                })?;
        }
        Ok(())
    }

    /// Codegen for variable declarations with optional initialization.
    fn codegen_variable_decl(
        &mut self,
        var: &axle_ast::declaration::VariableDecl,
    ) -> Result<(), CodegenError> {
        // Get variable type, checking type_map if the declared type is Inferred
        let var_type = match &var.var_type {
            Some(ty) if ty != &axle_ast::AxleType::Inferred => ty.clone(),
            _ => {
                // Try to get the type from type_map (set by sema type inference)
                let key = NodeKey::new(var.span.start);
                self.type_map
                    .get(&key)
                    .cloned()
                    .ok_or(CodegenError::Internal {
                        message: "Variable declaration missing type".to_string(),
                    })?
            }
        };

        let alloca = self.create_entry_block_alloca(&var.name, &var_type)?;

        if let Some(init) = &var.initializer {
            let value = self.codegen_expression(init)?;
            self.builder
                .build_store(alloca, value)
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to store variable initializer".to_string(),
                })?;
        }

        self.scope.define(var.name.clone(), alloca);
        Ok(())
    }

    /// Codegen for if-else statements with optional else-if chain.
    fn codegen_if_statement(
        &mut self,
        condition: &axle_ast::Expression,
        then_block: &axle_ast::Block,
        else_block: &Option<axle_ast::Block>,
        else_if: &Option<Box<Statement>>,
    ) -> Result<(), CodegenError> {
        let cond = self.codegen_expression(condition)?;
        let cond_bool = cond.into_int_value();

        let function = self.current_function.ok_or(CodegenError::Internal {
            message: "If statement outside function context".to_string(),
        })?;

        let then_bb = self.context.append_basic_block(function, "then");
        let else_bb = self.context.append_basic_block(function, "else");
        let merge_bb = self.context.append_basic_block(function, "merge");

        self.builder
            .build_conditional_branch(cond_bool, then_bb, else_bb)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit conditional branch".to_string(),
            })?;

        // Then block
        self.builder.position_at_end(then_bb);
        for s in &then_block.statements {
            self.codegen_statement(s)?;
        }
        if self
            .builder
            .get_insert_block()
            .ok_or(CodegenError::Internal {
                message: "No insert block".to_string(),
            })?
            .get_terminator()
            .is_none()
        {
            self.builder
                .build_unconditional_branch(merge_bb)
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to emit then-to-merge branch".to_string(),
                })?;
        }

        // Else block
        self.builder.position_at_end(else_bb);
        if let Some(else_blk) = else_block {
            for s in &else_blk.statements {
                self.codegen_statement(s)?;
            }
        } else if let Some(else_if_stmt) = else_if {
            self.codegen_statement(else_if_stmt)?;
        }
        if self
            .builder
            .get_insert_block()
            .ok_or(CodegenError::Internal {
                message: "No insert block".to_string(),
            })?
            .get_terminator()
            .is_none()
        {
            self.builder
                .build_unconditional_branch(merge_bb)
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to emit else-to-merge branch".to_string(),
                })?;
        }

        self.builder.position_at_end(merge_bb);
        Ok(())
    }

    /// Codegen for while loops with break/continue support.
    fn codegen_while_loop(
        &mut self,
        condition: &axle_ast::Expression,
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        let function = self.current_function.ok_or(CodegenError::Internal {
            message: "While loop outside function context".to_string(),
        })?;

        let cond_bb = self.context.append_basic_block(function, "while_cond");
        let body_bb = self.context.append_basic_block(function, "while_body");
        let exit_bb = self.context.append_basic_block(function, "while_exit");

        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to branch to loop condition".to_string(),
            })?;

        // Condition block
        self.builder.position_at_end(cond_bb);
        let cond = self.codegen_expression(condition)?;
        let cond_bool = cond.into_int_value();
        self.builder
            .build_conditional_branch(cond_bool, body_bb, exit_bb)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit loop condition branch".to_string(),
            })?;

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

        if self
            .builder
            .get_insert_block()
            .ok_or(CodegenError::Internal {
                message: "No insert block".to_string(),
            })?
            .get_terminator()
            .is_none()
        {
            self.builder
                .build_unconditional_branch(cond_bb)
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to branch back to condition".to_string(),
                })?;
        }

        self.builder.position_at_end(exit_bb);
        Ok(())
    }

    /// Codegen for C-style for loops (init; condition; update).
    fn codegen_for_loop(
        &mut self,
        init: &Option<Box<Statement>>,
        condition: &Option<axle_ast::Expression>,
        update: &Option<axle_ast::Expression>,
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        if let Some(init_stmt) = init {
            self.codegen_statement(init_stmt)?;
        }

        let function = self.current_function.ok_or(CodegenError::Internal {
            message: "For loop outside function context".to_string(),
        })?;

        let cond_bb = self.context.append_basic_block(function, "for_cond");
        let body_bb = self.context.append_basic_block(function, "for_body");
        let update_bb = self.context.append_basic_block(function, "for_update");
        let exit_bb = self.context.append_basic_block(function, "for_exit");

        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to branch to loop condition".to_string(),
            })?;

        // Condition block
        self.builder.position_at_end(cond_bb);
        if let Some(cond) = condition {
            let cond_val = self.codegen_expression(cond)?;
            let cond_bool = cond_val.into_int_value();
            self.builder
                .build_conditional_branch(cond_bool, body_bb, exit_bb)
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to emit loop condition branch".to_string(),
                })?;
        } else {
            self.builder
                .build_unconditional_branch(body_bb)
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to branch to loop body".to_string(),
                })?;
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

        if self
            .builder
            .get_insert_block()
            .ok_or(CodegenError::Internal {
                message: "No insert block".to_string(),
            })?
            .get_terminator()
            .is_none()
        {
            self.builder
                .build_unconditional_branch(update_bb)
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to branch to update".to_string(),
                })?;
        }

        // Update block
        self.builder.position_at_end(update_bb);
        if let Some(upd) = update {
            self.codegen_expression(upd)?;
        }
        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to branch back to condition".to_string(),
            })?;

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
    /// Must be called after body block code is generated.
    fn emit_counted_loop_update(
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
            .build_load(self.context.i64_type(), index_alloca, "__index_val")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to load loop counter for increment".to_string(),
            })?;
        let one = self.context.i64_type().const_int(1, false);
        let incremented = self
            .builder
            .build_int_add(index_val.into_int_value(), one, "__index_inc")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to increment loop counter".to_string(),
            })?;
        self.builder
            .build_store(index_alloca, incremented)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to store incremented counter".to_string(),
            })?;

        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to branch back to condition".to_string(),
            })?;

        // Exit block
        self.builder.position_at_end(exit_bb);
        Ok(())
    }

    /// Codegen for for-of loops (for item of collection).
    /// Transforms to: for (i64 __idx = 0; __idx < array.len; __idx++) { item = array[__idx]; body }
    /// Also handles Range expressions like `for (i of 1..10)`.
    /// Supports destructuring: `for ([x, y] of pairs)`
    fn codegen_for_of(
        &mut self,
        pattern: &axle_ast::ForPattern,
        iterable: &axle_ast::Expression,
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        // Check for destructuring pattern first
        let is_destructure = matches!(pattern, axle_ast::ForPattern::Destructure(_));
        let var_name = match pattern {
            axle_ast::ForPattern::Identifier(name) => name.clone(),
            axle_ast::ForPattern::Destructure(_) => "__for_of_destructure".to_string(),
        };

        // Check if iterable is a Range expression (start..end)
        if let ExpressionKind::Binary { left, op, right } = &iterable.kind {
            if matches!(op, axle_ast::expression::BinaryOp::Range | axle_ast::expression::BinaryOp::RangeInclusive) {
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
                    message: "Cannot iterate over array of unknown size".to_string(),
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
            message: "For-of loop outside function context".to_string(),
        })?;

        // Create basic blocks
        let cond_bb = self.context.append_basic_block(function, "for_of_cond");
        let body_bb = self.context.append_basic_block(function, "for_of_body");
        let update_bb = self.context.append_basic_block(function, "for_of_update");
        let exit_bb = self.context.append_basic_block(function, "for_of_exit");

        // Initialize loop counter to 0
        let index_alloca =
            self.create_entry_block_alloca("__for_of_index", &axle_ast::AxleType::I64)?;
        let zero = self.context.i64_type().const_int(0, false);
        self.builder
            .build_store(index_alloca, zero)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to initialize loop counter".to_string(),
            })?;

        // Branch to condition check
        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to branch to loop condition".to_string(),
            })?;

        // Condition block: __index < array_size
        self.builder.position_at_end(cond_bb);
        let index_val = self
            .builder
            .build_load(self.context.i64_type(), index_alloca, "__index_val")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to load loop counter".to_string(),
            })?;
        let size_val = self.context.i64_type().const_int(array_size, false);
        let cond = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::SLT,
                index_val.into_int_value(),
                size_val,
                "for_of_cond",
            )
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to build condition".to_string(),
            })?;
        self.builder
            .build_conditional_branch(cond, body_bb, exit_bb)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to branch on condition".to_string(),
            })?;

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
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to compute array element address".to_string(),
                })?
        };
        let elem_val = self
            .builder
            .build_load(self.type_mapper.map_type(&elem_type)?, elem_ptr, &var_name)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to load array element".to_string(),
            })?;

        // Handle destructuring or simple binding
        if is_destructure {
            if let axle_ast::ForPattern::Destructure(names) = pattern {
                // Bind each destructured element
                self.bind_destructured_value(&elem_type, elem_val, names)?;
            }
        } else {
            // Simple identifier binding
            let var_alloca = self.create_entry_block_alloca(&var_name, &elem_type)?;
            self.builder
                .build_store(var_alloca, elem_val)
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to store loop variable".to_string(),
                })?;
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

        // Emit update and exit blocks (shared with for-in)
        self.emit_counted_loop_update(index_alloca, cond_bb, update_bb, exit_bb)
    }

    /// Codegen for for-in loops (for index in collection).
    /// Handles both arrays (iterates 0 to size-1) and ranges (start to end).
    /// Supports destructuring: `for ([a, b] in pairs)`
    fn codegen_for_in(
        &mut self,
        pattern: &axle_ast::ForPattern,
        iterable: &axle_ast::Expression,
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        // For-in loops iterate indices, so destructuring is only meaningful with ranges
        // (which can destructure each integer in the range)
        let var_name = match pattern {
            axle_ast::ForPattern::Identifier(name) => name.clone(),
            axle_ast::ForPattern::Destructure(_names) => {
                // For-in with destructuring is only supported for ranges, not arrays
                // (we'd be destructuring integers, which doesn't make sense)
                return Err(CodegenError::Internal {
                    message: "Destructuring in for-in array loops not supported (use for-of instead)"
                        .to_string(),
                });
            }
        };

        // Check if iterable is a Range expression (start..end)
        if let ExpressionKind::Binary { left, op, right } = &iterable.kind {
            if matches!(op, axle_ast::expression::BinaryOp::Range | axle_ast::expression::BinaryOp::RangeInclusive) {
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
                    message: "Cannot iterate over array of unknown size".to_string(),
                })?
            }
            _ => {
                return Err(CodegenError::Internal {
                    message: format!("For-in can only iterate over arrays, got: {:?}", array_type),
                })
            }
        };

        let function = self.current_function.ok_or(CodegenError::Internal {
            message: "For-in loop outside function context".to_string(),
        })?;

        // Create basic blocks
        let cond_bb = self.context.append_basic_block(function, "for_in_cond");
        let body_bb = self.context.append_basic_block(function, "for_in_body");
        let update_bb = self.context.append_basic_block(function, "for_in_update");
        let exit_bb = self.context.append_basic_block(function, "for_in_exit");

        // Initialize loop counter to 0
        let index_alloca = self.create_entry_block_alloca(&var_name, &axle_ast::AxleType::I64)?;
        let zero = self.context.i64_type().const_int(0, false);
        self.builder
            .build_store(index_alloca, zero)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to initialize loop counter".to_string(),
            })?;
        self.scope.define(var_name.clone(), index_alloca);

        // Branch to condition check
        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to branch to loop condition".to_string(),
            })?;

        // Condition block: __index < array_size
        self.builder.position_at_end(cond_bb);
        let index_val = self
            .builder
            .build_load(self.context.i64_type(), index_alloca, "__index_val")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to load loop counter".to_string(),
            })?;
        let size_val = self.context.i64_type().const_int(array_size, false);
        let cond = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::SLT,
                index_val.into_int_value(),
                size_val,
                "for_in_cond",
            )
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to build condition".to_string(),
            })?;
        self.builder
            .build_conditional_branch(cond, body_bb, exit_bb)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to branch on condition".to_string(),
            })?;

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

        // Emit update and exit blocks (shared with for-of)
        self.emit_counted_loop_update(index_alloca, cond_bb, update_bb, exit_bb)
    }

    /// Helper: Codegen for-of loop over a Range expression (start..end).
    /// Binds the loop index value directly (not array elements).
    fn codegen_for_of_range(
        &mut self,
        var_name: &str,
        start_expr: &axle_ast::Expression,
        end_expr: &axle_ast::Expression,
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        // Codegen start and end expressions as i64
        let start_val = self.codegen_expression(start_expr)?;
        let end_val = self.codegen_expression(end_expr)?;

        let start_i64 = start_val.into_int_value();
        let end_i64 = end_val.into_int_value();

        let function = self.current_function.ok_or(CodegenError::Internal {
            message: "For-of range loop outside function context".to_string(),
        })?;

        // Create basic blocks
        let cond_bb = self.context.append_basic_block(function, "for_of_range_cond");
        let body_bb = self.context.append_basic_block(function, "for_of_range_body");
        let update_bb = self.context.append_basic_block(function, "for_of_range_update");
        let exit_bb = self.context.append_basic_block(function, "for_of_range_exit");

        // Initialize loop counter to start
        let index_alloca = self.create_entry_block_alloca("__for_of_range_index", &axle_ast::AxleType::I64)?;
        self.builder
            .build_store(index_alloca, start_i64)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to initialize for-of range counter".to_string(),
            })?;

        // Branch to condition check
        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to branch to for-of range condition".to_string(),
            })?;

        // Condition block: __index < end
        self.builder.position_at_end(cond_bb);
        let index_val = self
            .builder
            .build_load(self.context.i64_type(), index_alloca, "__index_val")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to load for-of range counter".to_string(),
            })?;
        let cond = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::SLT,
                index_val.into_int_value(),
                end_i64,
                "for_of_range_cond",
            )
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to build for-of range condition".to_string(),
            })?;
        self.builder
            .build_conditional_branch(cond, body_bb, exit_bb)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to branch on for-of range condition".to_string(),
            })?;

        // Body block
        self.builder.position_at_end(body_bb);

        // Bind loop variable to current index value
        let var_alloca = self.create_entry_block_alloca(var_name, &axle_ast::AxleType::I64)?;
        self.builder
            .build_store(var_alloca, index_val)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to store loop variable".to_string(),
            })?;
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

        // Emit update and exit blocks
        self.emit_counted_loop_update(index_alloca, cond_bb, update_bb, exit_bb)
    }

    /// Helper: Codegen for-in loop over a Range expression (start..end).
    fn codegen_for_in_range(
        &mut self,
        var_name: &str,
        start_expr: &axle_ast::Expression,
        end_expr: &axle_ast::Expression,
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        // Codegen start and end expressions as i64
        let start_val = self.codegen_expression(start_expr)?;
        let end_val = self.codegen_expression(end_expr)?;

        let start_i64 = start_val.into_int_value();
        let end_i64 = end_val.into_int_value();

        let function = self.current_function.ok_or(CodegenError::Internal {
            message: "For-in range loop outside function context".to_string(),
        })?;

        // Create basic blocks
        let cond_bb = self.context.append_basic_block(function, "for_range_cond");
        let body_bb = self.context.append_basic_block(function, "for_range_body");
        let update_bb = self.context.append_basic_block(function, "for_range_update");
        let exit_bb = self.context.append_basic_block(function, "for_range_exit");

        // Initialize loop counter to start
        let index_alloca = self.create_entry_block_alloca(var_name, &axle_ast::AxleType::I64)?;
        self.builder
            .build_store(index_alloca, start_i64)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to initialize range loop counter".to_string(),
            })?;
        self.scope.define(var_name.to_string(), index_alloca);

        // Branch to condition check
        self.builder
            .build_unconditional_branch(cond_bb)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to branch to range loop condition".to_string(),
            })?;

        // Condition block: __index < end
        self.builder.position_at_end(cond_bb);
        let index_val = self
            .builder
            .build_load(self.context.i64_type(), index_alloca, "__index_val")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to load range loop counter".to_string(),
            })?;
        let cond = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::SLT,
                index_val.into_int_value(),
                end_i64,
                "for_range_cond",
            )
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to build range loop condition".to_string(),
            })?;
        self.builder
            .build_conditional_branch(cond, body_bb, exit_bb)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to branch on range condition".to_string(),
            })?;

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

        // Emit update and exit blocks
        self.emit_counted_loop_update(index_alloca, cond_bb, update_bb, exit_bb)
    }

    /// Codegen super call: calls parent class constructor with arguments.
    /// Codegen super call: calls the parent class constructor.
    fn codegen_super_call(
        &mut self,
        args: &[axle_ast::Expression],
        _span: axle_common::Span,
    ) -> Result<(), CodegenError> {
        // Look up `self` in scope (should exist in constructors)
        let self_ptr = self
            .scope
            .lookup("self")
            .ok_or(CodegenError::Internal {
                message: "super() call outside of constructor (no 'self' in scope)".to_string(),
            })?;

        // Get the type of self from current function name
        // Constructors are named ClassName_new, so extract ClassName
        let current_fn = self.current_function.ok_or(CodegenError::Internal {
            message: "super() call outside of function context".to_string(),
        })?;

        let fn_name = current_fn
            .get_name()
            .to_string_lossy()
            .to_string();

        // Extract class name from ClassName_new
        let class_name = if fn_name.ends_with("_new") {
            fn_name[..fn_name.len() - 4].to_string()
        } else {
            return Err(CodegenError::Internal {
                message: "super() call not in a constructor (function name should end with _new)"
                    .to_string(),
            });
        };

        // Look up parent class from TypeMapper
        let parent_class_name = self
            .type_mapper
            .get_class_parent(&class_name)
            .ok_or(CodegenError::Internal {
                message: format!(
                    "super() call in class {} which has no parent class",
                    class_name
                ),
            })?;

        // Look up parent constructor
        let parent_constructor_name = format!("{}_new", parent_class_name);
        let parent_constructor = self
            .functions
            .get(&parent_constructor_name)
            .copied()
            .ok_or(CodegenError::Internal {
                message: format!(
                    "Parent class {} has no constructor {}",
                    parent_class_name, parent_constructor_name
                ),
            })?;

        // Build argument list: self + all args
        let mut arg_values = vec![self_ptr.into()];
        for arg in args {
            arg_values.push(self.codegen_expression(arg)?);
        }

        let arg_refs: Vec<_> = arg_values.iter().map(|v| (*v).into()).collect();

        self.builder
            .build_call(parent_constructor, &arg_refs, &parent_constructor_name)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit parent constructor call".to_string(),
            })?;

        Ok(())
    }

    /// Helper: Bind destructured tuple/struct elements to variable names.
    /// For `for ([x, y] of pairs)`, extract field 0 to x, field 1 to y, etc.
    fn bind_destructured_value(
        &mut self,
        elem_type: &axle_ast::AxleType,
        elem_value: BasicValueEnum<'ctx>,
        names: &[String],
    ) -> Result<(), CodegenError> {
        // Handle Tuple types
        if let axle_ast::AxleType::Tuple(field_types) = elem_type {
            if names.len() != field_types.len() {
                return Err(CodegenError::Internal {
                    message: format!(
                        "Destructuring mismatch: {} names but {} tuple elements",
                        names.len(),
                        field_types.len()
                    ),
                });
            }

            // Extract and bind each tuple field
            let tuple_struct_type = self.type_mapper.map_type(elem_type)?;
            let tuple_struct = tuple_struct_type.into_struct_type();

            // elem_value should be a pointer to the tuple struct on the stack
            let tuple_ptr = if elem_value.is_pointer_value() {
                elem_value.into_pointer_value()
            } else {
                // If it's not a pointer, we need to allocate and store it
                let alloca = self
                    .builder
                    .build_alloca(tuple_struct, "destructure_tuple_alloca")
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to allocate destructure tuple".to_string(),
                    })?;
                self.builder
                    .build_store(alloca, elem_value)
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to store destructure tuple value".to_string(),
                    })?;
                alloca
            };

            // Extract and bind each field
            for (i, (name, field_type)) in names.iter().zip(field_types.iter()).enumerate() {
                let field_ptr = self
                    .builder
                    .build_struct_gep(tuple_struct, tuple_ptr, i as u32, &format!("destructure_{}", name))
                    .map_err(|_| CodegenError::LlvmError {
                        message: format!("Failed to extract destructure field: {}", name),
                    })?;

                let field_llvm_type = self.type_mapper.map_type(field_type)?;
                let field_val = self
                    .builder
                    .build_load(field_llvm_type, field_ptr, name)
                    .map_err(|_| CodegenError::LlvmError {
                        message: format!("Failed to load destructure field: {}", name),
                    })?;

                // Allocate and store the field value
                let var_alloca = self.create_entry_block_alloca(name, field_type)?;
                self.builder
                    .build_store(var_alloca, field_val)
                    .map_err(|_| CodegenError::LlvmError {
                        message: format!("Failed to store destructure field: {}", name),
                    })?;
                self.scope.define(name.clone(), var_alloca);
            }
            Ok(())
        } else if let axle_ast::AxleType::Named { name: struct_name, .. } = elem_type {
            // Handle struct types by name
            let struct_type = self
                .type_mapper
                .get_struct(struct_name)
                .ok_or(CodegenError::Internal {
                    message: format!("Unknown struct type for destructuring: {}", struct_name),
                })?;

            // Convert elem_value to a pointer if needed
            let struct_ptr = if elem_value.is_pointer_value() {
                elem_value.into_pointer_value()
            } else {
                // If it's not a pointer, allocate and store it
                let alloca = self
                    .builder
                    .build_alloca(struct_type, "destructure_struct_alloca")
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to allocate destructure struct".to_string(),
                    })?;
                self.builder
                    .build_store(alloca, elem_value)
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to store destructure struct value".to_string(),
                    })?;
                alloca
            };

            // Extract and bind each field in order
            for (i, name) in names.iter().enumerate() {
                // Lookup the field type by name
                let field_type = self.type_mapper
                    .get_field_type_by_name(struct_name, name)
                    .ok_or_else(|| CodegenError::Internal {
                        message: format!("Unknown field '{}' on struct '{}'", name, struct_name),
                    })?;

                let field_ptr = self
                    .builder
                    .build_struct_gep(struct_type, struct_ptr, i as u32, &format!("destructure_{}", name))
                    .map_err(|_| CodegenError::LlvmError {
                        message: format!("Failed to extract destructure field: {}", name),
                    })?;

                // Load the field value using its actual type
                let llvm_field_type = self.type_mapper.map_type(&field_type)?;
                let field_val = self
                    .builder
                    .build_load(llvm_field_type, field_ptr, name)
                    .map_err(|_| CodegenError::LlvmError {
                        message: format!("Failed to load destructure field: {}", name),
                    })?;

                // Allocate and store the field value
                let var_alloca = self
                    .create_entry_block_alloca(name, &field_type)?;
                self.builder
                    .build_store(var_alloca, field_val)
                    .map_err(|_| CodegenError::LlvmError {
                        message: format!("Failed to store destructure field: {}", name),
                    })?;
                self.scope.define(name.clone(), var_alloca);
            }
            Ok(())
        } else {
            Err(CodegenError::Internal {
                message: format!(
                    "Cannot destructure non-tuple type: {:?}",
                    elem_type
                ),
            })
        }
    }

    /// Codegen nested declaration: inner class/struct within a function or class body.
    /// MVP: Register the type with name mangling but defer code generation to later.
    fn codegen_nested_declaration(
        &mut self,
        decl: &axle_ast::Declaration,
    ) -> Result<(), CodegenError> {
        use axle_ast::DeclarationKind;

        match &decl.kind {
            DeclarationKind::Struct(s) => {
                // MVP: For nested structs, just declare the type
                // Full implementation would support capturing outer scope
                self.declare_struct_type(s)?;
                Ok(())
            }
            DeclarationKind::Class(c) => {
                // MVP: For nested classes, just declare the type
                self.declare_class_type(c)?;
                Ok(())
            }
            DeclarationKind::Function(f) => {
                // Declare nested function (similar to declaring a closure)
                self.declare_function(f)?;
                // Generate the nested function body
                self.codegen_function(f)
            }
            _ => {
                // Other declaration types (variables, interfaces) not supported nested
                Err(CodegenError::Internal {
                    message: "This declaration type cannot be nested".to_string(),
                })
            }
        }
    }

    /// Codegen for for-each loops (iterate over collection values).
    /// For-each is semantically equivalent to for-of in Axle (iterates over values, not indices).
    fn codegen_for_each(
        &mut self,
        variable: &str,
        iterable: &axle_ast::Expression,
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        // For-each iterates over collection values (same as for-of).
        // Delegates to for-of with the variable name as the pattern.
        self.codegen_for_of(
            &axle_ast::ForPattern::Identifier(variable.to_string()),
            iterable,
            body,
        )
    }

    /// Codegen for do-while loops.
    fn codegen_do_while(
        &mut self,
        body: &axle_ast::Block,
        condition: &axle_ast::Expression,
    ) -> Result<(), CodegenError> {
        let function = self.current_function.ok_or(CodegenError::Internal {
            message: "Do-while loop outside function context".to_string(),
        })?;

        let body_bb = self.context.append_basic_block(function, "do_body");
        let cond_bb = self.context.append_basic_block(function, "do_cond");
        let exit_bb = self.context.append_basic_block(function, "do_exit");

        self.builder
            .build_unconditional_branch(body_bb)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to branch to do-while body".to_string(),
            })?;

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

        if self
            .builder
            .get_insert_block()
            .ok_or(CodegenError::Internal {
                message: "No insert block".to_string(),
            })?
            .get_terminator()
            .is_none()
        {
            self.builder
                .build_unconditional_branch(cond_bb)
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to branch to do-while condition".to_string(),
                })?;
        }

        // Condition block
        self.builder.position_at_end(cond_bb);
        let cond = self.codegen_expression(condition)?;
        let cond_bool = cond.into_int_value();
        self.builder
            .build_conditional_branch(cond_bool, body_bb, exit_bb)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit do-while condition branch".to_string(),
            })?;

        self.builder.position_at_end(exit_bb);
        Ok(())
    }

    /// Codegen for nested blocks with scope management.
    pub fn codegen_block(&mut self, block: &axle_ast::Block) -> Result<(), CodegenError> {
        self.scope.push();
        self.defer_stack.push(Vec::new());

        for s in &block.statements {
            self.codegen_statement(s)?;
        }

        self.emit_defers()?;

        self.defer_stack.pop();
        self.scope.pop();

        Ok(())
    }

    /// Codegen for break statements.
    fn codegen_break(&mut self) -> Result<(), CodegenError> {
        let break_target = self
            .loop_context
            .last()
            .ok_or(CodegenError::Internal {
                message: "Break outside loop".to_string(),
            })?
            .break_block;

        self.builder
            .build_unconditional_branch(break_target)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit break branch".to_string(),
            })?;

        Ok(())
    }

    /// Codegen for continue statements.
    fn codegen_continue(&mut self) -> Result<(), CodegenError> {
        let continue_target = self
            .loop_context
            .last()
            .ok_or(CodegenError::Internal {
                message: "Continue outside loop".to_string(),
            })?
            .continue_block;

        self.builder
            .build_unconditional_branch(continue_target)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit continue branch".to_string(),
            })?;

        Ok(())
    }

    /// Codegen for defer statements (push to defer stack for LIFO cleanup).
    fn codegen_defer(&mut self, deferred: &Statement) -> Result<(), CodegenError> {
        // Defer handling: evaluate any initialization now, store cleanup action.
        // For MVP, we defer Free statements by extracting the pointer.
        match &deferred.kind {
            StatementKind::Free(expr) => {
                let ptr = self.codegen_expression(expr)?;
                if let Some(defer_frame) = self.defer_stack.last_mut() {
                    defer_frame.push(DeferAction {
                        ptr: ptr.into_pointer_value(),
                    });
                }
                Ok(())
            }
            _ => Err(CodegenError::Internal {
                message: "Only defer free() is supported".to_string(),
            }),
        }
    }

    /// Codegen for free statements.
    fn codegen_free(&mut self, expr: &axle_ast::Expression) -> Result<(), CodegenError> {
        let ptr = self.codegen_expression(expr)?;
        let free_fn = self.runtime_fns.get(fn_name::FREE).ok_or(CodegenError::Internal {
            message: format!("{} function not available", fn_name::FREE),
        })?;

        self.builder
            .build_call(*free_fn, &[ptr.into()], "")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit free call".to_string(),
            })?;

        Ok(())
    }

    /// Emit deferred cleanup operations in LIFO order.
    fn emit_defers(&mut self) -> Result<(), CodegenError> {
        if let Some(defer_frame) = self.defer_stack.last() {
            for defer in defer_frame.iter().rev() {
                let free_fn = self.runtime_fns.get(fn_name::FREE).ok_or(CodegenError::Internal {
                    message: format!("{} function not available", fn_name::FREE),
                })?;

                self.builder
                    .build_call(*free_fn, &[defer.ptr.into()], "")
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to emit deferred free call".to_string(),
                    })?;
            }
        }
        Ok(())
    }

    /// Codegen unset statement: mark a variable as invalid.
    fn codegen_unset_stmt(
        &mut self,
        name: &str,
        span: axle_common::Span,
    ) -> Result<(), CodegenError> {
        let _ptr = self.scope.lookup_required(name, span)?;

        // Store null/zero value
        let expr = axle_ast::Expression::new(ExpressionKind::Identifier(name.to_string()), span);
        self.codegen_unset(&expr)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::declaration::VariableDecl;
    use axle_ast::types::AxleType;
    use axle_ast::{Block, Expression, ExpressionKind};
    use axle_common::Span;
    use inkwell::context::Context;

    fn create_i32_literal(value: i32) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(value as i64), Span::dummy())
    }

    /// Test that variable declarations with errors are handled properly.
    #[test]
    fn test_variable_decl_without_type_errors() {
        let context = Box::leak(Box::new(Context::create()));
        let mut codegen = Codegen::new(context, "test");

        // Variable without type should error
        let var = VariableDecl {
            name: "x".to_string(),
            var_type: None, // Missing type
            initializer: None,
            mutability: axle_ast::declaration::Mutability::Mutable,
            is_shared: false,
            is_atomic: false,
            is_volatile: false,
            span: axle_ast::Span::dummy(),
        };

        let result = codegen.codegen_variable_decl(&var);
        assert!(result.is_err(), "Variable without type should error");
    }

    /// Test that break outside a loop returns an error.
    #[test]
    fn test_break_outside_loop_errors() {
        let context = Box::leak(Box::new(Context::create()));
        let mut codegen = Codegen::new(context, "test");
        let result = codegen.codegen_break();
        assert!(result.is_err());
    }

    /// Test that continue outside a loop returns an error.
    #[test]
    fn test_continue_outside_loop_errors() {
        let context = Box::leak(Box::new(Context::create()));
        let mut codegen = Codegen::new(context, "test");
        let result = codegen.codegen_continue();
        assert!(result.is_err());
    }

    /// Test that empty blocks can be codegenned.
    #[test]
    fn test_empty_block() {
        let context = Box::leak(Box::new(Context::create()));
        let mut codegen = Codegen::new(context, "test");
        codegen.scope.push();

        let block = Block::empty(Span::dummy());
        let result = codegen.codegen_block(&block);

        assert!(result.is_ok());
        assert_eq!(codegen.scope.depth(), 2); // pushed but not popped by codegen
    }

    /// Test that defer stack is managed properly.
    #[test]
    fn test_defer_stack_management() {
        let context = Box::leak(Box::new(Context::create()));
        let mut codegen = Codegen::new(context, "test");

        // Initial state: one global defer frame
        assert_eq!(codegen.defer_stack.len(), 1);

        // Push a new frame
        codegen.defer_stack.push(Vec::new());
        assert_eq!(codegen.defer_stack.len(), 2);
    }
}
