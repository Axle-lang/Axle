use crate::codegen::Codegen;
use crate::error::{internal_err, llvm_err, CodegenError};
use crate::ir::{error_messages, labels};
use inkwell::values::BasicValueEnum;

impl<'ctx> Codegen<'ctx> {
    /// Helper: Bind destructured tuple/struct elements to variable names.
    /// For `for ([x, y] of pairs)`, extract field 0 to x, field 1 to y, etc.
    /// Destructure a tuple into named bindings.
    fn bind_destructured_tuple(
        &mut self,
        field_types: &[axle_ast::AxleType],
        elem_value: BasicValueEnum<'ctx>,
        names: &[String],
    ) -> Result<(), CodegenError> {
        if names.len() != field_types.len() {
            return Err(internal_err(format!(
                "{}: {} names but {} tuple elements",
                error_messages::ERR_DESTRUCTURE_MISMATCH,
                names.len(),
                field_types.len()
            )));
        }

        // Extract and bind each tuple field
        let tuple_type = axle_ast::AxleType::Tuple(field_types.to_vec());
        let tuple_struct_type = self.type_mapper.map_type(&tuple_type)?;
        let tuple_struct = tuple_struct_type.into_struct_type();

        // elem_value should be a pointer to the tuple struct on the stack
        let tuple_ptr = if elem_value.is_pointer_value() {
            elem_value.into_pointer_value()
        } else {
            // If it's not a pointer, we need to allocate and store it
            let alloca = self
                .builder
                .build_alloca(tuple_struct, labels::DESTRUCTURE_TUPLE_ALLOCA)
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_ALLOC_DESTRUCTURE_TUPLE))?;
            self.builder
                .build_store(alloca, elem_value)
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_STORE_TUPLE_DESTRUCTURE))?;
            alloca
        };

        // Extract and bind each field
        for (i, (name, field_type)) in names.iter().zip(field_types.iter()).enumerate() {
            let field_ptr = self
                .builder
                .build_struct_gep(
                    tuple_struct,
                    tuple_ptr,
                    i as u32,
                    &format!("destructure_{}", name),
                )
                .map_err(|_| llvm_err(format!("{}: {}", error_messages::ERR_DESTRUCTURE_EXTRACT_FIELD, name)))?;

            let field_llvm_type = self.type_mapper.map_type(field_type)?;
            let field_val = self
                .builder
                .build_load(field_llvm_type, field_ptr, name)
                .map_err(|_| llvm_err(format!("{}: {}", error_messages::ERR_DESTRUCTURE_LOAD_FIELD, name)))?;

            // Allocate and store the field value
            let var_alloca = self.create_entry_block_alloca(name, field_type)?;
            self.builder
                .build_store(var_alloca, field_val)
                .map_err(|_| llvm_err(format!("{}: {}", error_messages::ERR_DESTRUCTURE_STORE_FIELD, name)))?;
            self.scope.define(name.clone(), var_alloca);
        }
        Ok(())
    }

    /// Destructure a struct (by name) into named bindings.
    fn bind_destructured_struct(
        &mut self,
        struct_name: &str,
        elem_value: BasicValueEnum<'ctx>,
        names: &[String],
    ) -> Result<(), CodegenError> {
        // Handle struct types by name
        let struct_type = self
            .type_mapper
            .get_struct(struct_name)
            .ok_or_else(|| internal_err(format!("{}: {}", error_messages::ERR_DESTRUCTURE_UNKNOWN_STRUCT, struct_name)))?;

        // Convert elem_value to a pointer if needed
        let struct_ptr = if elem_value.is_pointer_value() {
            elem_value.into_pointer_value()
        } else {
            // If it's not a pointer, allocate and store it
            let alloca = self
                .builder
                .build_alloca(struct_type, labels::DESTRUCTURE_STRUCT_ALLOCA)
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_ALLOC_DESTRUCTURE_STRUCT))?;
            self.builder
                .build_store(alloca, elem_value)
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_STORE_STRUCT_DESTRUCTURE))?;
            alloca
        };

        // Extract and bind each field in order
        for name in names.iter() {
            // Lookup the field type by name
            let field_type = self
                .type_mapper
                .get_field_type_by_name(struct_name, name)
                .ok_or_else(|| internal_err(format!("{}: '{}' on struct '{}'", error_messages::ERR_DESTRUCTURE_UNKNOWN_FIELD, name, struct_name)))?;

            // Use the actual field index from the struct definition (not the loop index)
            let field_idx = self
                .type_mapper
                .get_field_index(struct_name, name)
                .ok_or_else(|| internal_err(format!("{}: '{}' on struct '{}'", error_messages::ERR_DESTRUCTURE_UNKNOWN_FIELD, name, struct_name)))?;

            let field_ptr = self
                .builder
                .build_struct_gep(
                    struct_type,
                    struct_ptr,
                    field_idx,
                    &format!("destructure_{}", name),
                )
                .map_err(|_| llvm_err(format!("{}: {}", error_messages::ERR_DESTRUCTURE_EXTRACT_FIELD, name)))?;

            // Load the field value using its actual type
            let llvm_field_type = self.type_mapper.map_type(&field_type)?;
            let field_val = self
                .builder
                .build_load(llvm_field_type, field_ptr, name)
                .map_err(|_| llvm_err(format!("{}: {}", error_messages::ERR_DESTRUCTURE_LOAD_FIELD, name)))?;

            // Allocate and store the field value
            let var_alloca = self.create_entry_block_alloca(name, &field_type)?;
            self.builder
                .build_store(var_alloca, field_val)
                .map_err(|_| llvm_err(format!("{}: {}", error_messages::ERR_DESTRUCTURE_STORE_FIELD, name)))?;
            self.scope.define(name.clone(), var_alloca);
        }
        Ok(())
    }

    /// Dispatch destructuring to tuple or struct handler based on type.
    pub fn bind_destructured_value(
        &mut self,
        elem_type: &axle_ast::AxleType,
        elem_value: BasicValueEnum<'ctx>,
        names: &[String],
    ) -> Result<(), CodegenError> {
        match elem_type {
            axle_ast::AxleType::Tuple(field_types) => {
                self.bind_destructured_tuple(field_types, elem_value, names)
            }
            axle_ast::AxleType::Named {
                name: struct_name, ..
            } => self.bind_destructured_struct(struct_name, elem_value, names),
            _ => Err(internal_err(format!("{}: {:?}", error_messages::ERR_DESTRUCTURE_NON_TUPLE, elem_type))),
        }
    }
}
