use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::ir::labels;
use crate::ir::error_messages;
use axle_ast::Expression;
use axle_common::abi::fn_name;
use inkwell::values::BasicValueEnum;

impl<'ctx> Codegen<'ctx> {
    /// Codegen malloc<T>(count): heap allocate memory for T[count].
    pub fn codegen_malloc(
        &mut self,
        target_type: &axle_ast::AxleType,
        count: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Verify the target type is valid
        let _llvm_type = self.type_mapper.map_type(target_type)?;

        // Get the size of one element
        let elem_size = self.type_mapper.size_of_type(target_type);
        if elem_size == 0 {
            return Err(CodegenError::TypeMappingError {
                message: format!("Cannot determine size of type {:?}", target_type),
                span: None,
            });
        }

        // Codegen the count expression
        let count_val = self.codegen_expression(count)?;
        let count_int = count_val.into_int_value();

        // Calculate total size: elem_size * count
        let elem_size_const = self.context.i64_type().const_int(elem_size, false);
        let total_size = self
            .builder
            .build_int_mul(count_int, elem_size_const, "malloc_size")
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_MALLOC_SIZE))?;

        // Call malloc runtime function
        let malloc_fn = self.get_runtime_function(fn_name::MALLOC)?;

        let malloc_result = self
            .builder
            .build_call(malloc_fn, &[total_size.into()], labels::MALLOC_CALL)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_MALLOC))?;

        // Malloc returns a void pointer; cast to the target type pointer
        let result_ptr =
            malloc_result
                .try_as_basic_value()
                .left()
                .ok_or(CodegenError::Internal {
                    message: error_messages::ERR_MALLOC_VOID.to_string(),
                })?;

        Ok(result_ptr)
    }

    /// Codegen arena_allocate<T>(): allocate from arena.
    pub fn codegen_arena_allocate(
        &mut self,
        target_type: &axle_ast::AxleType,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Get the size of the target type
        let elem_size = self.type_mapper.size_of_type(target_type);
        if elem_size == 0 {
            return Err(CodegenError::TypeMappingError {
                message: format!("Cannot determine size of type {:?}", target_type),
                span: None,
            });
        }

        // Create a size constant
        let size_const = self.context.i64_type().const_int(elem_size, false);

        // Call arena_allocate runtime function
        let arena_fn = self.get_runtime_function(fn_name::ARENA_ALLOCATE)?;

        let result = self
            .builder
            .build_call(arena_fn, &[size_const.into()], labels::ARENA_ALLOC_CALL)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_ARENA_ALLOC))?;

        result
            .try_as_basic_value()
            .left()
            .ok_or(CodegenError::Internal {
                message: error_messages::ERR_ARENA_ALLOC_VOID.to_string(),
            })
    }

    /// Codegen refcount_increment(obj): increment reference count for shared<T>.
    pub fn codegen_refcount_increment(
        &mut self,
        obj: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let obj_val = self.codegen_expression(obj)?;

        let refcount_fn = self.get_runtime_function(fn_name::REFCOUNT_INCREMENT)?;

        self.builder
            .build_call(refcount_fn, &[obj_val.into()], labels::REFCOUNT_INC_CALL)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_REFCOUNT_INCREMENT))?;

        Ok(obj_val)
    }

    /// Codegen refcount_decrement(obj): decrement reference count for shared<T>.
    pub fn codegen_refcount_decrement(
        &mut self,
        obj: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let obj_val = self.codegen_expression(obj)?;

        let refcount_fn = self.get_runtime_function(fn_name::REFCOUNT_DECREMENT)?;

        self.builder
            .build_call(refcount_fn, &[obj_val.into()], labels::REFCOUNT_DEC_CALL)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_REFCOUNT_DECREMENT))?;

        Ok(obj_val)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, Span};
    use inkwell::context::Context;

    #[test]
    fn test_malloc_i32() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        // Create a dummy function context for LLVM instruction building
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let func = codegen
            .module
            .add_function("test_malloc_i32", fn_type, None);
        let entry_bb = context.append_basic_block(func, labels::ENTRY);
        codegen.builder.position_at_end(entry_bb);
        codegen.current_function = Some(func);

        let count = Expression::with_type(
            ExpressionKind::IntLiteral(10),
            Span::dummy(),
            axle_ast::AxleType::I32,
        );

        let result = codegen.codegen_malloc(&axle_ast::AxleType::I32, &count);
        assert!(result.is_ok());
    }

    #[test]
    fn test_malloc_i64() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        // Create a dummy function context for LLVM instruction building
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let func = codegen
            .module
            .add_function("test_malloc_i64", fn_type, None);
        let entry_bb = context.append_basic_block(func, labels::ENTRY);
        codegen.builder.position_at_end(entry_bb);
        codegen.current_function = Some(func);

        let count = Expression::with_type(
            ExpressionKind::IntLiteral(5),
            Span::dummy(),
            axle_ast::AxleType::I64,
        );

        let result = codegen.codegen_malloc(&axle_ast::AxleType::I64, &count);
        assert!(result.is_ok());
    }

    #[test]
    fn test_arena_allocate() {
        let context = Context::create();
        let mut codegen = Codegen::new(&context, "test");

        // Create a dummy function context for LLVM instruction building
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let func = codegen.module.add_function("test_arena", fn_type, None);
        let entry_bb = context.append_basic_block(func, labels::ENTRY);
        codegen.builder.position_at_end(entry_bb);
        codegen.current_function = Some(func);

        let result = codegen.codegen_arena_allocate(&axle_ast::AxleType::I32);
        assert!(result.is_ok());
    }
}
