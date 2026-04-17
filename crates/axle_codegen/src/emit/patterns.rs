use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::emit::error_messages;
use crate::emit::labels;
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
            message: error_messages::ERR_SWITCH_OUTSIDE_FUNCTION.to_string(),
        })?;

        // Create blocks
        let merge_bb = self
            .context
            .append_basic_block(function, labels::SWITCH_MERGE);
        let default_bb = self
            .context
            .append_basic_block(function, labels::SWITCH_DEFAULT);

        // Create case blocks and collect (value, block) pairs
        let mut case_blocks = Vec::new();
        for (i, case) in cases.iter().enumerate() {
            let case_bb = self
                .context
                .append_basic_block(function, &format!("{}{}", labels::SWITCH_CASE_PREFIX, i));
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
                        message: error_messages::ERR_NON_CONSTANT_SWITCH.to_string(),
                    });
                }
            }
        }

        // Build switch instruction
        let switch_val_int = switch_val.into_int_value();
        self.builder
            .build_switch(switch_val_int, default_bb, &switch_cases)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BUILD_SWITCH))?;

        // Codegen case bodies
        for (case, case_bb) in case_blocks {
            self.builder.position_at_end(case_bb);
            self.codegen_block(&case.body)?;
            self.ensure_block_branches_to(merge_bb)?;
        }

        // Codegen default body
        self.builder.position_at_end(default_bb);
        if let Some(default_block) = default {
            self.codegen_block(default_block)?;
        }
        self.ensure_block_branches_to(merge_bb)?;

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
                message: error_messages::ERR_MATCH_NO_ARMS.to_string(),
            });
        }

        let function = self.current_function.ok_or(CodegenError::Internal {
            message: error_messages::ERR_MATCH_OUTSIDE_FUNCTION.to_string(),
        })?;

        // Evaluate the match value (once, at the beginning)
        let test_val = self.codegen_expression(value)?;

        // Save current block for branching
        let entry_bb = self
            .builder
            .get_insert_block()
            .ok_or(CodegenError::Internal {
                message: error_messages::ERR_MATCH_NO_CURRENT_BLOCK.to_string(),
            })?;

        // Create merge block for phi node
        let merge_bb = self
            .context
            .append_basic_block(function, labels::MATCH_MERGE);

        // Create blocks for each arm
        let arm_bbs: Vec<BasicBlock> = arms
            .iter()
            .enumerate()
            .map(|(i, _)| {
                self.context
                    .append_basic_block(function, &format!("{}{}", labels::MATCH_ARM_PREFIX, i))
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
            self.ensure_block_branches_to(merge_bb)?;
        }

        // Build dispatch logic (if/else chain)
        self.builder.position_at_end(entry_bb);
        let mut current_bb = entry_bb;

        for (i, arm) in arms.iter().enumerate() {
            self.builder.position_at_end(current_bb);

            let is_last = i == arms.len() - 1;

            // Match condition — all arms test their pattern (no special-casing the last arm)
            match &arm.pattern {
                axle_ast::Pattern::Literal(expr) => {
                    let pattern_val = self.codegen_expression(expr)?;
                    let cond = self
                        .builder
                        .build_int_compare(
                            inkwell::IntPredicate::EQ,
                            test_val.into_int_value(),
                            pattern_val.into_int_value(),
                            labels::MATCH_COND,
                        )
                        .map_err(|_| llvm_err(error_messages::ERR_FAILED_COMPARE_MATCH_VAL))?;

                    if is_last {
                        // Last literal arm: no match → fall through to merge (undefined behavior
                        // in non-exhaustive match, but emit a fallthrough rather than crash)
                        self.builder
                            .build_conditional_branch(cond, arm_bbs[i], merge_bb)
                            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BRANCH_MATCH))?;
                    } else {
                        let next_bb = self.context.append_basic_block(
                            function,
                            &format!("{}{}", labels::MATCH_CHECK_PREFIX, i + 1),
                        );
                        self.builder
                            .build_conditional_branch(cond, arm_bbs[i], next_bb)
                            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BRANCH_MATCH))?;
                        current_bb = next_bb;
                    }
                }
                axle_ast::Pattern::Wildcard | axle_ast::Pattern::Binding(_) => {
                    // Wildcard / binding always matches — unconditional branch
                    self.builder
                        .build_unconditional_branch(arm_bbs[i])
                        .map_err(|_| llvm_err(error_messages::ERR_FAILED_BRANCH_MATCHING_ARM))?;
                }
                axle_ast::Pattern::Variant { .. } => {
                    return Err(CodegenError::Internal {
                        message: error_messages::ERR_ENUM_VARIANT_NOT_IMPLEMENTED.to_string(),
                    });
                }
                axle_ast::Pattern::Or(_) | axle_ast::Pattern::Range { .. } => {
                    // TODO(codegen): implement Or/Range pattern lowering
                    return Err(CodegenError::Internal {
                        message: "Or/Range patterns not yet implemented in codegen".to_string(),
                    });
                }
            }
        }

        // Position at merge block and create phi node
        self.builder.position_at_end(merge_bb);

        if !arm_values.is_empty() {
            let phi = self
                .builder
                .build_phi(arm_values[0].0.get_type(), "match_result")
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_CREATE_PHI))?;

            for (val, bb) in arm_values {
                phi.add_incoming(&[(&val, bb)]);
            }

            Ok(phi.as_basic_value())
        } else {
            Err(CodegenError::Internal {
                message: error_messages::ERR_MATCH_NO_ARMS.to_string(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::NodeId;
    use inkwell::context::Context;

    #[test]
    fn test_switch_creates_valid_blocks() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        // Set up a minimal function context
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let func = codegen.module.add_function("test_switch", fn_type, None);
        let entry_bb = context.append_basic_block(func, labels::ENTRY);
        codegen.builder.position_at_end(entry_bb);
        codegen.current_function = Some(func);

        // Create a simple switch expression
        let switch_expr = Expression::with_type(
            axle_ast::ExpressionKind::IntLiteral(42),
            axle_ast::Span::new(0, 2),
            axle_ast::AxleType::I32,
        NodeId::new(0),
        );

        // Create a simple case
        let case_expr = Expression::with_type(
            axle_ast::ExpressionKind::IntLiteral(42),
            axle_ast::Span::new(0, 2),
            axle_ast::AxleType::I32,
        NodeId::new(0),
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
        assert!(
            result.is_ok(),
            "Switch codegen should succeed with valid case"
        );
    }

    #[test]
    fn test_match_expression_structure() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        // Set up minimal function context
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let func = codegen.module.add_function("test_match", fn_type, None);
        let entry_bb = context.append_basic_block(func, labels::ENTRY);
        codegen.builder.position_at_end(entry_bb);
        codegen.current_function = Some(func);

        // Create a match expression with one arm
        let match_val = Expression::with_type(
            axle_ast::ExpressionKind::IntLiteral(1),
            axle_ast::Span::new(0, 1),
            axle_ast::AxleType::I32,
        NodeId::new(0),
        );

        // Create one arm with a literal pattern
        let pattern_expr = Expression::with_type(
            axle_ast::ExpressionKind::IntLiteral(1),
            axle_ast::Span::new(0, 1),
            axle_ast::AxleType::I32,
        NodeId::new(0),
        );
        let arm_pattern = axle_ast::Pattern::Literal(pattern_expr);
        let arm_expr = Expression::with_type(
            axle_ast::ExpressionKind::IntLiteral(100),
            axle_ast::Span::new(0, 3),
            axle_ast::AxleType::I32,
        NodeId::new(0),
        );

        let arm = axle_ast::MatchArm {
            pattern: arm_pattern,
            body: arm_expr,
            span: axle_ast::Span::dummy(),
        };

        // Attempt match codegen—should produce a valid value
        let result = codegen.codegen_match(&match_val, &[arm]);
        assert!(
            result.is_ok(),
            "Match expression should succeed with valid arm"
        );
    }
}
