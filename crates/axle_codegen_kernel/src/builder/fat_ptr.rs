//! Fat-pointer (two-pointer aggregate) plumbing for [`FnBuilder`].
//!
//! A *fat pointer* is the LLVM `{ ptr, ptr }` a back-end uses to carry a
//! code pointer alongside a companion data / environment pointer as one
//! first-class value — a function value's `{ code, env }`, a closure, a
//! bounded slice's `{ base, len_ptr }`, … This module builds and splits
//! that pair and owns the single definition of its layout.
//!
//! Pure inkwell mechanism — references no Axle domain type (R-09). Which
//! half means what is the caller's convention; the kernel only assembles
//! and disassembles the aggregate.

use inkwell::context::Context;
use inkwell::types::{BasicType, StructType};
use inkwell::values::{PointerValue, StructValue};
use inkwell::AddressSpace;

use super::{expect_aggregate_struct, expect_ptr, FnBuilder, IrResult};

/// The `{ ptr, ptr }` fat-pointer struct type — both halves opaque
/// pointers in the default address space. The single definition of the
/// two-pointer layout, shared by every site that builds or splits one
/// (LLVM interns the anonymous struct, so all sites agree by identity).
pub fn fat_pointer_type(ctx: &Context) -> StructType<'_> {
    let ptr = ctx.ptr_type(AddressSpace::default()).as_basic_type_enum();
    ctx.struct_type(&[ptr, ptr], false)
}

impl<'ctx, 'a> FnBuilder<'ctx, 'a> {
    /// Assemble a `{ code, data }` fat pointer from its two pointer halves.
    ///
    /// # Errors
    /// Propagates an inkwell [`super::IrError`] from the underlying
    /// `insertvalue` sequence.
    pub fn build_fat_pointer(
        &self,
        code: PointerValue<'ctx>,
        data: PointerValue<'ctx>,
        name: &str,
    ) -> IrResult<StructValue<'ctx>> {
        let undef = fat_pointer_type(self.ctx).get_undef();
        let with_code = self.insert_value(undef, code, 0, name)?;
        let with_code = expect_aggregate_struct(with_code, "fat pointer intermediate is a struct")?;
        let full = self.insert_value(with_code, data, 1, name)?;
        expect_aggregate_struct(full, "fat pointer is a struct")
    }

    /// Split a `{ code, data }` fat pointer into its two pointer halves.
    ///
    /// # Errors
    /// Propagates an inkwell [`super::IrError`], or an
    /// [`super::IrError::Shape`] if a half is not a pointer.
    pub fn split_fat_pointer(
        &self,
        fat: StructValue<'ctx>,
        code_name: &str,
        data_name: &str,
    ) -> IrResult<(PointerValue<'ctx>, PointerValue<'ctx>)> {
        let code = expect_ptr(
            self.extract_value(fat, 0, code_name)?,
            "fat pointer code half is a pointer",
        )?;
        let data = expect_ptr(
            self.extract_value(fat, 1, data_name)?,
            "fat pointer data half is a pointer",
        )?;
        Ok((code, data))
    }
}
