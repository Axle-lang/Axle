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

use super::{expect_ptr, FnBuilder, IrResult, Packing, Pointer, Struct, StructRepr, Types};

/// The `{ ptr, ptr }` fat-pointer struct type — both halves opaque
/// pointers in the default address space. The single definition of the
/// two-pointer layout, shared by every site that builds or splits one
/// (LLVM interns the anonymous struct, so all sites agree by identity).
pub fn fat_pointer_type(types: Types<'_>) -> StructRepr<'_> {
    let ptr = types.pointer().into();
    types.struct_of(&[ptr, ptr], Packing::Padded)
}

impl<'ctx, 'a> FnBuilder<'ctx, 'a> {
    /// Assemble a `{ code, data }` fat pointer from its two pointer halves.
    ///
    /// # Errors
    /// Propagates an inkwell [`super::IrError`] from the underlying
    /// `insertvalue` sequence.
    pub fn build_fat_pointer(
        &self,
        code: Pointer<'ctx>,
        data: Pointer<'ctx>,
        name: &str,
    ) -> IrResult<Struct<'ctx>> {
        let undef = fat_pointer_type(self.types()).undef();
        let with_code = self.insert_field(undef, code, 0, name)?;
        self.insert_field(with_code, data, 1, name)
    }

    /// Split a `{ code, data }` fat pointer into its two pointer halves.
    ///
    /// # Errors
    /// Propagates an inkwell [`super::IrError`], or an
    /// [`super::IrError::Shape`] if a half is not a pointer.
    pub fn split_fat_pointer(
        &self,
        fat: Struct<'ctx>,
        code_name: &str,
        data_name: &str,
    ) -> IrResult<(Pointer<'ctx>, Pointer<'ctx>)> {
        let code = expect_ptr(
            self.extract_field(fat, 0, code_name)?,
            "fat pointer code half is a pointer",
        )?;
        let data = expect_ptr(
            self.extract_field(fat, 1, data_name)?,
            "fat pointer data half is a pointer",
        )?;
        Ok((code, data))
    }
}
