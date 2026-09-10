//! [`FnBuilder`] SIMD vector ops — lane-wise compares and element access.
//!
//! Fourth `impl` block for [`super::FnBuilder`]. inkwell's `build_int_compare`
//! / `build_float_compare` are generic over the math-value trait and yield a
//! `<N x i1>` vector for vector operands; these wrappers pin the vector case to
//! concrete `VectorValue` so the auto-vectorize / SIMD-builtin paths get the
//! same guarded surface as the scalar `int_compare` / `float_compare`. Being a
//! descendant module of the struct's, it reaches the private `builder` field.

use inkwell::values::{BasicValue, BasicValueEnum, IntValue, VectorValue};

use super::{FloatCmp, FnBuilder, IntCmp, IrResult};

impl<'ctx, 'a> FnBuilder<'ctx, 'a> {
    /// Lane-wise integer compare `lhs <op> rhs` → `<N x i1>`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn vector_int_compare(
        &self,
        cmp: IntCmp,
        lhs: VectorValue<'ctx>,
        rhs: VectorValue<'ctx>,
        name: &str,
    ) -> IrResult<VectorValue<'ctx>> {
        Ok(self
            .builder
            .build_int_compare(cmp.to_llvm(), lhs, rhs, name)?)
    }

    /// Lane-wise float compare `lhs <op> rhs` → `<N x i1>`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn vector_float_compare(
        &self,
        cmp: FloatCmp,
        lhs: VectorValue<'ctx>,
        rhs: VectorValue<'ctx>,
        name: &str,
    ) -> IrResult<VectorValue<'ctx>> {
        Ok(self
            .builder
            .build_float_compare(cmp.to_llvm(), lhs, rhs, name)?)
    }

    /// Insert `element` at lane `index` of `vector` (`insertelement`).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn insert_element<V: BasicValue<'ctx>>(
        &self,
        vector: VectorValue<'ctx>,
        element: V,
        index: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<VectorValue<'ctx>> {
        Ok(self
            .builder
            .build_insert_element(vector, element, index, name)?)
    }

    /// Extract lane `index` of `vector` (`extractelement`).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn extract_element(
        &self,
        vector: VectorValue<'ctx>,
        index: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        Ok(self.builder.build_extract_element(vector, index, name)?)
    }

    /// `shufflevector left, right, mask`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn shuffle_vector(
        &self,
        left: VectorValue<'ctx>,
        right: VectorValue<'ctx>,
        mask: VectorValue<'ctx>,
        name: &str,
    ) -> IrResult<VectorValue<'ctx>> {
        Ok(self.builder.build_shuffle_vector(left, right, mask, name)?)
    }
}
