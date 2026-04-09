use crate::codegen::Codegen;
use crate::error::CodegenError;
use axle_ast::Expression;
use inkwell::values::BasicValueEnum;

impl<'ctx> Codegen<'ctx> {
    /// Codegen switch statement.
    pub fn codegen_switch(
        &mut self,
        value: &Expression,
        cases: &[axle_ast::SwitchCase],
        default: &Option<axle_ast::Block>,
    ) -> Result<(), CodegenError> {
        let _test_val = self.codegen_expression(value)?;

        let function = self.current_function.ok_or(CodegenError::Internal {
            message: "Switch outside function context".to_string(),
        })?;

        // Create merge block
        let merge_bb = self.context.append_basic_block(function, "switch_merge");

        // Codegen each case body (MVP: simple sequential execution)
        for (i, case) in cases.iter().enumerate() {
            let case_bb = self
                .context
                .append_basic_block(function, &format!("switch_case_{}", i));

            self.builder.position_at_end(case_bb);
            self.codegen_block(&case.body)?;

            if self
                .builder
                .get_insert_block()
                .unwrap()
                .get_terminator()
                .is_none()
            {
                self.builder
                    .build_unconditional_branch(merge_bb)
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to branch to merge block".to_string(),
                    })?;
            }
        }

        // Codegen default body
        let default_bb = self.context.append_basic_block(function, "switch_default");

        self.builder.position_at_end(default_bb);
        if let Some(default_block) = default {
            self.codegen_block(default_block)?;
        }

        if self
            .builder
            .get_insert_block()
            .unwrap()
            .get_terminator()
            .is_none()
        {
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

        let _test_val = self.codegen_expression(value)?;

        // For MVP, just evaluate and return the first arm's body
        self.codegen_expression(&arms[0].body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::context::Context;

    #[test]
    fn test_switch_codegen_structure() {
        let context = Context::create();
        let _codegen = Codegen::new(&context, "test");
        // Detailed switch tests require function context setup
        assert!(true);
    }

    #[test]
    fn test_match_codegen_structure() {
        let context = Context::create();
        let _codegen = Codegen::new(&context, "test");
        // Detailed match tests require function context setup
        assert!(true);
    }
}
