//! Codegen for `StructName { field1: …, field2: … }` literals.

use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::emit::{error_messages, labels};
use axle_ast::expression::FieldInit;
use inkwell::values::BasicValueEnum;

impl<'ctx> Codegen<'ctx> {
    /// Codegen StructInit: allocate struct and initialize fields.
    pub fn codegen_struct_init(
        &mut self,
        name: &str,
        fields: &[FieldInit],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Get the struct type.
        let struct_type = self
            .type_mapper
            .get_struct(name)
            .ok_or(CodegenError::Internal {
                message: format!("Unknown struct type: '{}'", name),
            })?;

        // Allocate struct on the stack — entry-block helper so a literal
        // in a loop body doesn't grow the stack every iteration.
        let alloca =
            self.create_entry_block_alloca_llvm(struct_type.into(), labels::STRUCT_ALLOCA)?;

        // Initialize each field.
        for (i, field_init) in fields.iter().enumerate() {
            let value = self.codegen_expression(&field_init.value)?;

            let gep = self
                .builder
                .build_struct_gep(struct_type, alloca, i as u32, &field_init.name)
                .map_err(|_| CodegenError::LlvmError {
                    message: format!("Failed to get field pointer: {}", field_init.name),
                })?;

            self.builder
                .build_store(gep, value)
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_STORE_FIELD))?;
        }

        Ok(alloca.into())
    }
}

#[cfg(test)]
mod tests {
    use crate::codegen::Codegen;
    use crate::emit::labels;
    use axle_ast::expression::FieldInit;
    use axle_ast::{
        Expression, ExpressionKind, NodeId, Span, StructDecl, StructField, Visibility,
    };
    use inkwell::context::Context;

    #[test]
    fn test_struct_init_basic() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        // Create a dummy function context for alloca.
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let func = codegen.module.add_function("test_func", fn_type, None);
        let entry_bb = context.append_basic_block(func, labels::ENTRY);
        codegen.builder.position_at_end(entry_bb);
        codegen.current_function = Some(func);

        // Create a simple Point struct.
        let strct = StructDecl {
            name: "Point".to_string(),
            fields: vec![StructField {
                name: "x".to_string(),
                field_type: axle_ast::AxleType::I32,
                annotations: vec![],
                visibility: Visibility::Public,
                is_shared: false,
                mutability: axle_ast::Mutability::Mutable,
                is_volatile: false,
                span: Span::dummy(),
            }],
            methods: vec![],
            generic_params: vec![],
            implements: vec![],
        };

        codegen.declare_struct_type(&strct).unwrap();

        // Create field init with type info.
        let field_init = FieldInit {
            name: "x".to_string(),
            value: Expression::with_type(
                ExpressionKind::IntLiteral(42),
                Span::new(0, 2),
                axle_ast::AxleType::I32,
                NodeId::new(0),
            ),
            span: Span::dummy(),
        };

        let result = codegen.codegen_struct_init("Point", &[field_init]);
        assert!(result.is_ok());
    }
}
