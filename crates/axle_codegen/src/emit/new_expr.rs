//! Codegen for `new ClassName(args)` — heap allocation + constructor
//! call.

use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::emit::{error_messages, labels};
use axle_ast::Expression;
use axle_common::abi::fn_name;
use inkwell::values::BasicValueEnum;

impl<'ctx> Codegen<'ctx> {
    /// Codegen New: allocate and construct a new instance on the heap.
    pub fn codegen_new(
        &mut self,
        class_name: &str,
        args: &[Expression],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Verify the class type exists.
        self.type_mapper
            .get_struct(class_name)
            .ok_or(CodegenError::Internal {
                message: format!("Unknown class type: '{}'", class_name),
            })?;

        // Calculate the size of the class.
        let size = self.type_mapper.size_of_type(&axle_ast::AxleType::Named {
            name: class_name.to_string(),
            generic_args: vec![],
        });

        // If size is 0 (not registered), error — type size must be known.
        if size == 0 {
            return Err(CodegenError::Internal {
                message: format!(
                    "Cannot allocate '{}': type size unknown (register fields first)",
                    class_name
                ),
            });
        }
        let alloc_size = size;

        // Call malloc to allocate on the heap.
        let size_val = self.context.i64_type().const_int(alloc_size, false);
        let raw_ptr = self.call_runtime_fn_returning_value(
            fn_name::MALLOC,
            &[size_val.into()],
            "new_ptr",
            error_messages::ERR_FAILED_MALLOC,
        )?;

        // Cast the raw pointer to the class type pointer.
        let class_ptr = self
            .builder
            .build_bit_cast(
                raw_ptr.into_pointer_value(),
                self.context.ptr_type(Default::default()),
                class_name,
            )
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_BITCAST))?
            .into_pointer_value();

        // Look for constructor (mangled: ClassName_new).
        let constructor_name = format!("{}{}", class_name, labels::CONSTRUCTOR_SUFFIX);
        if let Some(constructor) = self.functions.get(&constructor_name).copied() {
            // Call constructor with instance as first argument.
            let mut arg_values = vec![class_ptr.into()];
            for arg in args {
                arg_values.push(self.codegen_expression(arg)?);
            }

            let arg_refs: Vec<_> = arg_values.iter().map(|v| (*v).into()).collect();
            self.builder
                .build_call(constructor, &arg_refs, &constructor_name)
                .map_err(|_| llvm_err(error_messages::ERR_FAILED_CALL_CONSTRUCTOR))?;
        }

        Ok(class_ptr.into())
    }
}
