//! Reading a field out of a first-class aggregate, and writing one back.
//!
//! Not memory: these operate on an SSA struct or array value, where
//! [`super::memory`]'s `struct_gep` + load/store operate through a pointer.

use inkwell::values::{AggregateValue, AggregateValueEnum, BasicValue, BasicValueEnum};

use super::{FnBuilder, IrResult};

impl<'ctx> FnBuilder<'ctx, '_> {
    /// Extract field `index` of the aggregate `agg` (`extractvalue`). Returns
    /// the field as a [`BasicValueEnum`].
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError) (e.g. `index` out of range).
    pub fn extract_value<A: AggregateValue<'ctx>>(
        &self,
        agg: A,
        index: u32,
        name: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        Ok(self.builder.build_extract_value(agg, index, name)?)
    }

    /// Insert `value` at field `index` of the aggregate `agg`, named `name`
    /// — the guarded wrapper over `build_insert_value`. Returns an
    /// [`AggregateValueEnum`] (not a [`BasicValueEnum`]); downcast it with
    /// [`super::expect_aggregate_struct`] instead of the panicking
    /// `into_struct_value()`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError) (e.g. `index` out of range for
    /// the aggregate).
    pub fn insert_value<A: AggregateValue<'ctx>, V: BasicValue<'ctx>>(
        &self,
        agg: A,
        value: V,
        index: u32,
        name: &str,
    ) -> IrResult<AggregateValueEnum<'ctx>> {
        Ok(self.builder.build_insert_value(agg, value, index, name)?)
    }
}
