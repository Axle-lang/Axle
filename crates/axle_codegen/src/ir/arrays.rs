use crate::codegen::Codegen;
use crate::error::CodegenError;
use axle_ast::Expression;
use inkwell::types::BasicType;
use inkwell::values::BasicValueEnum;

impl<'ctx> Codegen<'ctx> {
    /// Codegen ArrayInit: allocate fixed-size array and initialize elements.
    pub fn codegen_array_init(
        &mut self,
        elements: &[Expression],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if elements.is_empty() {
            return Err(CodegenError::Internal {
                message: "Empty array initialization not yet supported".to_string(),
            });
        }

        // Get element type from the first element
        let elem_type = self.get_expr_type(&elements[0])?;
        let llvm_elem_type = self.type_mapper.map_type(&elem_type)?;

        // Allocate array on stack
        let array_type = llvm_elem_type.array_type(elements.len() as u32);
        let array_ptr = self
            .builder
            .build_alloca(array_type, "array_alloca")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to allocate array".to_string(),
            })?;

        // Initialize each element
        for (i, elem_expr) in elements.iter().enumerate() {
            let elem_value = self.codegen_expression(elem_expr)?;

            let elem_ptr = unsafe {
                self.builder
                    .build_in_bounds_gep(
                        array_type,
                        array_ptr,
                        &[
                            self.context.i32_type().const_int(0, false),
                            self.context.i32_type().const_int(i as u64, false),
                        ],
                        &format!("arr[{}]", i),
                    )
                    .map_err(|_| CodegenError::LlvmError {
                        message: format!("Failed to GEP array element {}", i),
                    })?
            };

            self.builder
                .build_store(elem_ptr, elem_value)
                .map_err(|_| CodegenError::LlvmError {
                    message: format!("Failed to store array element {}", i),
                })?;
        }

        Ok(array_ptr.into())
    }

    /// Codegen IndexAccess: load an element from an array using index.
    pub fn codegen_index_access(
        &mut self,
        object: &Expression,
        index: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Get the object (array pointer)
        let array_ptr = self.codegen_expression(object)?;

        // Get the array type from the object's type
        let obj_type = self.get_expr_type(object)?;
        let array_llvm_type = self.type_mapper.map_type(&obj_type)?;

        // Get the index
        let index_val = self.codegen_expression(index)?;
        let index_int = index_val.into_int_value();

        // GEP to the element
        let elem_ptr = unsafe {
            self.builder
                .build_in_bounds_gep(
                    array_llvm_type,
                    array_ptr.into_pointer_value(),
                    &[self.context.i32_type().const_int(0, false), index_int],
                    "arr_elem",
                )
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to GEP array element".to_string(),
                })?
        };

        // Load the element
        let elem_type = match &obj_type {
            axle_ast::AxleType::Array { element_type, .. } => element_type.as_ref().clone(),
            _ => {
                return Err(CodegenError::Internal {
                    message: "Index access requires array type".to_string(),
                })
            }
        };

        let llvm_elem_type = self.type_mapper.map_type(&elem_type)?;
        self.builder
            .build_load(llvm_elem_type, elem_ptr, "elem_load")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to load array element".to_string(),
            })
    }

    /// Codegen index assignment: store a value to an array element.
    /// Called from codegen_assignment when target is IndexAccess.
    pub fn codegen_index_assign(
        &mut self,
        object: &Expression,
        index: &Expression,
        value: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Get the object (array pointer)
        let array_ptr = self.codegen_expression(object)?;

        // Get the array type from the object's type
        let obj_type = self.get_expr_type(object)?;
        let array_llvm_type = self.type_mapper.map_type(&obj_type)?;

        // Get the index
        let index_val = self.codegen_expression(index)?;
        let index_int = index_val.into_int_value();

        // Codegen the value to store
        let store_val = self.codegen_expression(value)?;

        // GEP to the element
        let elem_ptr = unsafe {
            self.builder
                .build_in_bounds_gep(
                    array_llvm_type,
                    array_ptr.into_pointer_value(),
                    &[self.context.i32_type().const_int(0, false), index_int],
                    "arr_elem",
                )
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to GEP array element for assignment".to_string(),
                })?
        };

        // Store the value
        self.builder
            .build_store(elem_ptr, store_val)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to store array element".to_string(),
            })?;

        Ok(store_val)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, Span};
    use inkwell::context::Context;

    #[test]
    fn test_array_init_empty_errors() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        let result = codegen.codegen_array_init(&[]);
        assert!(result.is_err());
    }

    #[test]
    fn test_array_init_single_element() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        // Create a dummy function context for alloca
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let func = codegen.module.add_function("test_func", fn_type, None);
        let entry_bb = context.append_basic_block(func, "entry");
        codegen.builder.position_at_end(entry_bb);
        codegen.current_function = Some(func);

        let elem = Expression::with_type(
            ExpressionKind::IntLiteral(42),
            Span::dummy(),
            axle_ast::AxleType::I32,
        );

        let result = codegen.codegen_array_init(&[elem]);
        assert!(result.is_ok());
    }

    #[test]
    fn test_array_init_multiple_elements() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        // Create a dummy function context for alloca
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let func = codegen.module.add_function("test_func", fn_type, None);
        let entry_bb = context.append_basic_block(func, "entry");
        codegen.builder.position_at_end(entry_bb);
        codegen.current_function = Some(func);

        let elements = vec![
            Expression::with_type(
                ExpressionKind::IntLiteral(1),
                Span::dummy(),
                axle_ast::AxleType::I32,
            ),
            Expression::with_type(
                ExpressionKind::IntLiteral(2),
                Span::dummy(),
                axle_ast::AxleType::I32,
            ),
            Expression::with_type(
                ExpressionKind::IntLiteral(3),
                Span::dummy(),
                axle_ast::AxleType::I32,
            ),
        ];

        let result = codegen.codegen_array_init(&elements);
        assert!(result.is_ok());
    }
}
