//! Reading a field out of a first-class aggregate, and writing one back.
//!
//! Not memory: these operate on an SSA struct or array value, where
//! [`super::memory`]'s `struct_gep` + load/store operate through a pointer.
//!
//! Both doors are stated on a [`Struct`] rather than on "an aggregate",
//! because a field is what a struct has. LLVM lets an array take the same
//! instruction, and a caller that reached for it would be indexing storage
//! with an immediate — which is a `gep`, and says so.

use super::sealed::Wraps;
use super::{expect_aggregate_struct, FnBuilder, IrResult, Struct, Value, TERMINATED_INSTRUCTION};

/// The insert landed on something other than the struct it was handed.
///
/// LLVM answers `insertvalue` with "an aggregate", which is a struct or an
/// array; one arm of that is impossible here because the input was a struct.
const INSERT_LEFT_THE_STRUCT: &str = "inserting a field into a struct answers a struct";

impl<'ctx> FnBuilder<'ctx, '_> {
    /// Field `index` of `agg` (`extractvalue`).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError)
    /// — `index` out of range for the struct.
    pub fn extract_field(
        &self,
        agg: Struct<'ctx>,
        index: u32,
        name: &str,
    ) -> IrResult<Value<'ctx>> {
        self.emit(|b| b.build_extract_value(agg.llvm(), index, name))
    }

    /// `agg` with `value` written into field `index` (`insertvalue`).
    ///
    /// Answers a [`Struct`], so a run of inserts building one aggregate chains
    /// without a downcast between each: a fat pointer's two halves, a tagged
    /// nullable's flag then payload.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) if LLVM answers at
    /// another aggregate kind; otherwise propagates an inkwell
    /// [`BuilderError`](inkwell::builder::BuilderError) — `index` out of range.
    pub fn insert_field(
        &self,
        agg: Struct<'ctx>,
        value: impl Into<Value<'ctx>>,
        index: u32,
        name: &str,
    ) -> IrResult<Struct<'ctx>> {
        self.require_open_block(TERMINATED_INSTRUCTION)?;
        let written =
            self.builder
                .build_insert_value(agg.llvm(), value.into().llvm(), index, name)?;
        expect_aggregate_struct(written, INSERT_LEFT_THE_STRUCT)
    }
}
