use crate::codegen::Codegen;
use crate::error::CodegenError;
use axle_ast::Expression;
use inkwell::basic_block::BasicBlock;
use inkwell::values::BasicValueEnum;

impl<'ctx> Codegen<'ctx> {
    /// Codegen switch statement with proper case dispatching.
    pub fn codegen_switch(
        &mut self,
        value: &Expression,
        cases: &[axle_ast::SwitchCase],
        default: &Option<axle_ast::Block>,
    ) -> Result<(), CodegenError> {
        // Evaluate the switch value
        let switch_val = self.codegen_expression(value)?;

        let function = self.current_function.ok_or(CodegenError::Internal {
            message: "Switch outside function context".to_string(),
        })?;

        // Create blocks
        let merge_bb = self.context.append_basic_block(function, "switch_merge");
        let default_bb = self.context.append_basic_block(function, "switch_default");

        // Create case blocks and collect (value, block) pairs
        let mut case_blocks = Vec::new();
        for (i, case) in cases.iter().enumerate() {
            let case_bb = self
                .context
                .append_basic_block(function, &format!("switch_case_{}", i));
            case_blocks.push((case, case_bb));
        }

        // Build the switch instruction with all case values
        // Note: this requires integer values, so we assume switch values are integers
        let mut switch_cases = Vec::new();
        for (case, case_bb) in case_blocks.iter() {
            // Evaluate case value (should be a constant integer for proper switch)
            match &case.value.kind {
                axle_ast::ExpressionKind::IntLiteral(n) => {
                    let case_val = self.context.i32_type().const_int(*n as u64, true);
                    switch_cases.push((case_val, *case_bb));
                }
                _ => {
                    // Non-constant case value: fallback to if/else chain
                    // For now, skip this and just use a default behavior
                    return Err(CodegenError::Internal {
                        message: "Non-constant switch cases not yet supported".to_string(),
                    });
                }
            }
        }

        // Build switch instruction
        let switch_val_int = switch_val.into_int_value();
        self.builder
            .build_switch(switch_val_int, default_bb, &switch_cases)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to build switch instruction".to_string(),
            })?;

        // Codegen case bodies
        for (case, case_bb) in case_blocks {
            self.builder.position_at_end(case_bb);
            self.codegen_block(&case.body)?;

            // Add unconditional branch to merge if no terminator
            let block = self
                .builder
                .get_insert_block()
                .ok_or(CodegenError::Internal {
                    message: "Builder has no current block".to_string(),
                })?;
            if block.get_terminator().is_none() {
                self.builder
                    .build_unconditional_branch(merge_bb)
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to branch to merge block".to_string(),
                    })?;
            }
        }

        // Codegen default body
        self.builder.position_at_end(default_bb);
        if let Some(default_block) = default {
            self.codegen_block(default_block)?;
        }

        let block = self
            .builder
            .get_insert_block()
            .ok_or(CodegenError::Internal {
                message: "Builder has no current block".to_string(),
            })?;
        if block.get_terminator().is_none() {
            self.builder
                .build_unconditional_branch(merge_bb)
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to branch to merge block".to_string(),
                })?;
        }

        // Position at merge block for subsequent statements
        self.builder.position_at_end(merge_bb);
        Ok(())
    }

    /// Codegen match expression: match value { arm1, arm2, ... }.
    /// Uses if/else chain to dispatch to correct arm, then phi node to merge values.
    pub fn codegen_match(
        &mut self,
        value: &Expression,
        arms: &[axle_ast::MatchArm],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if arms.is_empty() {
            return Err(CodegenError::Internal {
                message: "Match expression with no arms".to_string(),
            });
        }

        let function = self.current_function.ok_or(CodegenError::Internal {
            message: "Match outside function context".to_string(),
        })?;

        // Evaluate the match value (once, at the beginning)
        let test_val = self.codegen_expression(value)?;

        // Save current block for branching
        let entry_bb = self.builder.get_insert_block().ok_or(CodegenError::Internal {
            message: "No current basic block for match".to_string(),
        })?;

        // Create merge block for phi node
        let merge_bb = self.context.append_basic_block(function, "match_merge");

        // Create blocks for each arm
        let arm_bbs: Vec<BasicBlock> = arms
            .iter()
            .enumerate()
            .map(|(i, _)| {
                self.context
                    .append_basic_block(function, &format!("match_arm_{}", i))
            })
            .collect();

        // Generate each arm body
        let mut arm_values: Vec<(BasicValueEnum<'ctx>, BasicBlock<'ctx>)> = Vec::new();
        for (arm, arm_bb) in arms.iter().zip(arm_bbs.iter()) {
            self.builder.position_at_end(*arm_bb);

            // Generate the arm body expression
            let arm_val = self.codegen_expression(&arm.body)?;
            arm_values.push((arm_val, *arm_bb));

            // Branch to merge if no terminator
            let block = self.builder.get_insert_block().ok_or(CodegenError::Internal {
                message: "Builder has no current block".to_string(),
            })?;
            if block.get_terminator().is_none() {
                self.builder
                    .build_unconditional_branch(merge_bb)
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to branch to merge block".to_string(),
                    })?;
            }
        }

        // Build dispatch logic (if/else chain)
        self.builder.position_at_end(entry_bb);
        let mut current_bb = entry_bb;

        for (i, arm) in arms.iter().enumerate() {
            self.builder.position_at_end(current_bb);

            let is_last = i == arms.len() - 1;

            if is_last {
                // Last arm, always jump to it
                self.builder
                    .build_unconditional_branch(arm_bbs[i])
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to branch to last arm".to_string(),
                    })?;
            } else {
                // Match condition
                match &arm.pattern {
                    axle_ast::Pattern::Literal(expr) => {
                        // Compare with pattern value
                        let pattern_val = self.codegen_expression(expr)?;
                        let cond = self
                            .builder
                            .build_int_compare(
                                inkwell::IntPredicate::EQ,
                                test_val.into_int_value(),
                                pattern_val.into_int_value(),
                                "match_cond",
                            )
                            .map_err(|_| CodegenError::LlvmError {
                                message: "Failed to compare match values".to_string(),
                            })?;

                        // Create block for next condition check
                        let next_bb = self
                            .context
                            .append_basic_block(function, &format!("match_check_{}", i + 1));

                        self.builder
                            .build_conditional_branch(cond, arm_bbs[i], next_bb)
                            .map_err(|_| CodegenError::LlvmError {
                                message: "Failed to branch on match condition".to_string(),
                            })?;

                        current_bb = next_bb;
                    }
                    axle_ast::Pattern::Wildcard | axle_ast::Pattern::Binding(_) => {
                        // Wildcard always matches
                        self.builder
                            .build_unconditional_branch(arm_bbs[i])
                            .map_err(|_| CodegenError::LlvmError {
                                message: "Failed to branch to matching arm".to_string(),
                            })?;
                    }
                    axle_ast::Pattern::Variant { .. } => {
                        return Err(CodegenError::Internal {
                            message: "Enum variant matching not yet implemented".to_string(),
                        });
                    }
                }
            }
        }

        // Position at merge block and create phi node
        self.builder.position_at_end(merge_bb);

        if !arm_values.is_empty() {
            let phi = self
                .builder
                .build_phi(arm_values[0].0.get_type(), "match_result")
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to create phi node".to_string(),
                })?;

            for (val, bb) in arm_values {
                phi.add_incoming(&[(&val, bb)]);
            }

            Ok(phi.as_basic_value())
        } else {
            Err(CodegenError::Internal {
                message: "No arms in match expression".to_string(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::context::Context;

    #[test]
    fn test_switch_creates_valid_blocks() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        // Set up a minimal function context
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let func = codegen.module.add_function("test_switch", fn_type, None);
        let entry_bb = context.append_basic_block(func, "entry");
        codegen.builder.position_at_end(entry_bb);
        codegen.current_function = Some(func);

        // Create a simple switch expression
        let switch_expr = Expression::with_type(
            axle_ast::ExpressionKind::IntLiteral(42),
            axle_ast::Span::new(0, 2),
            axle_ast::AxleType::I32,
        );

        // Create a simple case
        let case_expr = Expression::with_type(
            axle_ast::ExpressionKind::IntLiteral(42),
            axle_ast::Span::new(0, 2),
            axle_ast::AxleType::I32,
        );
        let case = axle_ast::SwitchCase {
            value: case_expr,
            body: axle_ast::Block {
                statements: vec![],
                span: axle_ast::Span::dummy(),
            },
            span: axle_ast::Span::dummy(),
        };

        // Attempt switch codegen—should not crash
        let result = codegen.codegen_switch(&switch_expr, &[case], &None);
        assert!(result.is_ok(), "Switch codegen should succeed with valid case");
    }

    #[test]
    fn test_match_expression_structure() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        // Set up minimal function context
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let func = codegen.module.add_function("test_match", fn_type, None);
        let entry_bb = context.append_basic_block(func, "entry");
        codegen.builder.position_at_end(entry_bb);
        codegen.current_function = Some(func);

        // Create a match expression with one arm
        let match_val = Expression::with_type(
            axle_ast::ExpressionKind::IntLiteral(1),
            axle_ast::Span::new(0, 1),
            axle_ast::AxleType::I32,
        );

        // Create one arm with a literal pattern
        let pattern_expr = Expression::with_type(
            axle_ast::ExpressionKind::IntLiteral(1),
            axle_ast::Span::new(0, 1),
            axle_ast::AxleType::I32,
        );
        let arm_pattern = axle_ast::Pattern::Literal(pattern_expr);
        let arm_expr = Expression::with_type(
            axle_ast::ExpressionKind::IntLiteral(100),
            axle_ast::Span::new(0, 3),
            axle_ast::AxleType::I32,
        );

        let arm = axle_ast::MatchArm {
            pattern: arm_pattern,
            body: arm_expr,
            span: axle_ast::Span::dummy(),
        };

        // Attempt match codegen—should produce a valid value
        let result = codegen.codegen_match(&match_val, &[arm]);
        assert!(result.is_ok(), "Match expression should succeed with valid arm");
    }
}
