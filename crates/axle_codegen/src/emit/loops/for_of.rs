//! `for x of array { body }` codegen — iterating array values.

use super::{
    match_range_expr, resolve_for_pattern_name, decompose_array_type, ArrayIterationLayout,
};
use crate::codegen::{Codegen, LoopContext};
use crate::error::{CodegenError, llvm_err};
use crate::emit::labels;
use axle_ast::{ExpressionKind, ForPattern};

impl<'ctx> Codegen<'ctx> {
    pub fn codegen_for_of(
        &mut self,
        pattern: &ForPattern,
        iterable: &axle_ast::Expression,
        body: &axle_ast::Block,
    ) -> Result<(), CodegenError> {
        // 1. `start..end` or `start..=end` → range-specialised path.
        if let Some((left, right, inclusive)) = match_range_expr(iterable) {
            let var_name = resolve_for_pattern_name(pattern);
            return self.codegen_for_of_range(&var_name, left, right, body, inclusive);
        }

        // 2. Array iteration: resolve the layout…
        let layout = self.prepare_array_iteration_layout(iterable)?;

        // 3. …stand up the counted-loop scaffolding…
        let (index_alloca, index_val, cond_bb, update_bb, exit_bb) = self
            .setup_array_loop_blocks(
                labels::FOR_OF_INDEX,
                layout.size,
                labels::FOR_OF_COND,
                labels::FOR_OF_BODY,
                labels::FOR_OF_UPDATE,
                labels::FOR_OF_EXIT,
                false, // counter is not scoped (used only for iteration).
            )?;

        // 4. …load the current element and bind it to the pattern.
        let elem_val =
            self.load_array_element_at_index(layout.base, &layout.elem_type, index_val)?;
        self.bind_for_of_loop_variable(pattern, &layout.elem_type, elem_val)?;

        // 5. Push break/continue context, emit body, pop.
        self.loop_context.push(LoopContext {
            continue_block: update_bb,
            break_block: exit_bb,
        });
        self.codegen_statements(&body.statements)?;
        self.loop_context.pop();

        // 6. Ensure the body branches to update, then emit update+exit.
        self.ensure_block_branches_to(update_bb)?;
        self.emit_counted_loop_update(index_alloca, cond_bb, update_bb, exit_bb)
    }

    /// Resolve the array base pointer, array size, and element type
    /// from the iterable expression.
    fn prepare_array_iteration_layout(
        &mut self,
        iterable: &axle_ast::Expression,
    ) -> Result<ArrayIterationLayout<'ctx>, CodegenError> {
        let base = self.codegen_iterable_base_pointer(iterable)?;
        let array_type = iterable.resolved_type.clone().ok_or_else(|| {
            CodegenError::Internal {
                message: format!(
                    "No resolved_type on for-of iterable at {:?}",
                    iterable.span
                ),
            }
        })?;
        let (elem_type, size) = decompose_array_type(&array_type)?;
        Ok(ArrayIterationLayout {
            base,
            size,
            elem_type,
        })
    }

    /// Get the array pointer to iterate over. For an identifier, that's
    /// the alloca itself (no load — we need the array storage, not the
    /// first element). For any other expression, fall back to the
    /// standard expression codegen.
    fn codegen_iterable_base_pointer(
        &mut self,
        iterable: &axle_ast::Expression,
    ) -> Result<inkwell::values::BasicValueEnum<'ctx>, CodegenError> {
        match &iterable.kind {
            ExpressionKind::Identifier(name) => {
                let ptr = self.scope.lookup_required(name, iterable.span)?;
                Ok(ptr.into())
            }
            _ => self.codegen_expression(iterable),
        }
    }

    /// Emit `GEP base, index` followed by a load — returning the element
    /// value at that index.
    ///
    /// SAFETY: `base` is a valid array of `elem_type` because it comes
    /// from the typed codegen of the for-of loop expression; the index
    /// is a counter bounded by `layout.size` (checked at the
    /// condition block). Out-of-bounds access would be a runtime error,
    /// not a codegen safety violation.
    fn load_array_element_at_index(
        &mut self,
        base: inkwell::values::BasicValueEnum<'ctx>,
        elem_type: &axle_ast::AxleType,
        index: inkwell::values::BasicValueEnum<'ctx>,
    ) -> Result<inkwell::values::BasicValueEnum<'ctx>, CodegenError> {
        let llvm_elem = self.type_mapper.map_type(elem_type)?;
        let index_int = index.into_int_value();
        let elem_ptr = unsafe {
            self.builder
                .build_gep(llvm_elem, base.into_pointer_value(), &[index_int], "elem_ptr")
                .map_err(|_| llvm_err("Failed to compute array element address"))?
        };
        self.builder
            .build_load(llvm_elem, elem_ptr, "elem_val")
            .map_err(|_| llvm_err("Failed to load array element"))
    }

    /// Bind the loaded element to the loop pattern — either a simple
    /// identifier or a destructure list.
    fn bind_for_of_loop_variable(
        &mut self,
        pattern: &ForPattern,
        elem_type: &axle_ast::AxleType,
        elem_val: inkwell::values::BasicValueEnum<'ctx>,
    ) -> Result<(), CodegenError> {
        match pattern {
            ForPattern::Identifier(name) => {
                self.bind_simple_loop_var(name, elem_type, elem_val)
            }
            ForPattern::Destructure(names) => {
                self.bind_destructured_value(elem_type, elem_val, names)
            }
        }
    }

    /// Allocate + store + scope-define for a simple `for x of …` binding.
    fn bind_simple_loop_var(
        &mut self,
        name: &str,
        elem_type: &axle_ast::AxleType,
        elem_val: inkwell::values::BasicValueEnum<'ctx>,
    ) -> Result<(), CodegenError> {
        let alloca = self.create_entry_block_alloca(name, elem_type)?;
        self.builder
            .build_store(alloca, elem_val)
            .map_err(|_| llvm_err("Failed to store loop variable"))?;
        self.scope.define(name.to_string(), alloca);
        Ok(())
    }
}
