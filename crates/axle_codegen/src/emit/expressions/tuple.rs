//! `codegen_tuple_init` — tuple literal construction.
use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::emit::{error_messages, labels};
use axle_ast::Expression;
use inkwell::values::BasicValueEnum;
impl<'ctx> Codegen<'ctx> {
    pub(super) fn codegen_tuple_init(
        &mut self,
        elements: &[Expression],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // MVP: Create anonymous tuple struct type and allocate on stack
        let field_types: Result<Vec<_>, _> = elements
            .iter()
            .map(|e| {
                let t = self.get_expr_type(e)?;
                self.type_mapper.map_type(&t)
            })
            .collect();
        let field_types = field_types?;
        // Create anonymous struct type for tuple
        let tuple_type = self.context.struct_type(&field_types, false);
        // Allocate tuple on stack — entry-block helper avoids stack
        // growth when the tuple literal appears inside a loop.
        let alloca =
            self.create_entry_block_alloca_llvm(tuple_type.into(), labels::TUPLE_ALLOCA)?;
        // Initialize each element
        for (i, elem_expr) in elements.iter().enumerate() {
            let elem_val = self.codegen_expression(elem_expr)?;
            let elem_ptr = self
                .builder
                .build_struct_gep(tuple_type, alloca, i as u32, &format!("tuple_elem_{}", i))
                .map_err(|_| llvm_err("Failed to get tuple element pointer"))?;
            self.builder
                .build_store(elem_ptr, elem_val)
                .map_err(|_| llvm_err("Failed to store tuple element"))?;
        }
        Ok(alloca.into())
    }
}
