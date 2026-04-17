use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::emit::error_messages;
use crate::emit::labels;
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

    /// Emit a free() call for a pointer value.
    ///
    /// Used by both direct `codegen_free` and deferred cleanup in `emit_defers`.
    /// This helper consolidates the LLVM IR emission for freeing memory.
    ///
    /// # Arguments
    /// * `ptr` - Pointer to free
    /// * `call_label` - Label for the call instruction
    /// * `err_msg` - Error message if the call fails
    ///
    /// # Returns
    /// - `Ok(())` if the free call was emitted successfully
    /// - `Err` if the free call fails
    pub(crate) fn emit_free_ptr(
        &mut self,
        ptr: inkwell::values::PointerValue<'ctx>,
        call_label: &str,
        err_msg: &str,
    ) -> Result<(), CodegenError> {
        let free_fn = self.get_runtime_function(fn_name::FREE)?;
        self.builder
            .build_call(free_fn, &[ptr.into()], call_label)
            .map_err(|_| llvm_err(err_msg))?;
        Ok(())
    }

    /// Allocate space in the entry block of the current function.
    ///
    /// This helper ensures that allocations are placed in the function's entry block
    /// (not in conditional branches), which is important for LLVM optimization and correctness.
    /// Used for variable storage, parameter binding, and temporary allocations.
    ///
    /// # Arguments
    /// * `name` - Debug name for the allocated memory
    /// * `ty` - Axle type to allocate
    ///
    /// # Returns
    /// Pointer to the allocated memory, or error if no current function exists.
    pub(crate) fn create_entry_block_alloca(
        &self,
        name: &str,
        ty: &axle_ast::types::AxleType,
    ) -> Result<inkwell::values::PointerValue<'ctx>, CodegenError> {
        let function = self.current_function.ok_or(CodegenError::Internal {
            message: error_messages::ERR_NO_CURRENT_FUNCTION.to_string(),
        })?;

        let entry = function
            .get_first_basic_block()
            .ok_or(CodegenError::Internal {
                message: error_messages::ERR_NO_ENTRY_BLOCK.to_string(),
            })?;

        let builder = self.context.create_builder();
        match entry.get_first_instruction() {
            Some(first_instr) => builder.position_before(&first_instr),
            None => builder.position_at_end(entry),
        }

        let llvm_type = self.type_mapper.map_type(ty)?;
        builder
            .build_alloca(llvm_type, name)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_ALLOCA))
    }

    /// Same as [`Codegen::create_entry_block_alloca`] but operates on an
    /// already-mapped LLVM type. Used by call sites that manufacture
    /// struct / tuple / array types directly (they bypass the
    /// AxleType → LLVM mapping).
    ///
    /// Routing every `build_alloca` through an entry-block helper is the
    /// audit's BUG-C7 fix: without it, an `alloca` inside a loop body
    /// grows the stack frame every iteration.
    pub(crate) fn create_entry_block_alloca_llvm(
        &self,
        llvm_type: inkwell::types::BasicTypeEnum<'ctx>,
        name: &str,
    ) -> Result<inkwell::values::PointerValue<'ctx>, CodegenError> {
        let function = self.current_function.ok_or(CodegenError::Internal {
            message: error_messages::ERR_NO_CURRENT_FUNCTION.to_string(),
        })?;

        let entry = function
            .get_first_basic_block()
            .ok_or(CodegenError::Internal {
                message: error_messages::ERR_NO_ENTRY_BLOCK.to_string(),
            })?;

        let builder = self.context.create_builder();
        match entry.get_first_instruction() {
            Some(first_instr) => builder.position_before(&first_instr),
            None => builder.position_at_end(entry),
        }

        builder
            .build_alloca(llvm_type, name)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_ALLOCA))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, NodeId, Span};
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
            NodeId::new(0),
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
            NodeId::new(0),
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
