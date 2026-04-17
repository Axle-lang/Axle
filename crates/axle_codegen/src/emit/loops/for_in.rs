//! `for i in 0..n { body }` codegen — iterating indices.

use crate::codegen::{Codegen, LoopContext};
use crate::error::{CodegenError, llvm_err};
use crate::emit::{error_messages, labels};
use axle_ast::{ExpressionKind, ForPattern};

impl<'ctx> Codegen<'ctx> {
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

}
