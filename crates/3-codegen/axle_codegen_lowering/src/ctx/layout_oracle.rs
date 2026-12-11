//! The target's ABI layout, asked through the codegen carrier.
//!
//! Entry: a pinned module data layout and a sized machine type. Exit: byte
//! counts as `i64` literals, the spelling every allocator and every
//! overflow-checked size product can fold. The mechanism is the LLVM kernel's
//! [`AbiLayout`]; this file only puts it where a lowerer holding the carrier
//! reaches for it.

use axle_common::IntBits;

use axle_codegen_llvm_kernel::ir::Int;
use axle_codegen_llvm_kernel::machine::AbiLayout;
use axle_codegen_llvm_kernel::types::{Repr, StructRepr};
use axle_codegen_llvm_kernel::widths::SignFill;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Build the ABI-layout oracle from this module's pinned datalayout
    /// (`module_target::pin`). The LLVM mechanism lives in the LLVM kernel
    /// ([`AbiLayout`]), so lowerers query concrete `align N` /
    /// `dereferenceable(N)` / allocation sizes without reaching for the target
    /// data at each site.
    pub(crate) fn abi_layout(&self) -> AbiLayout {
        AbiLayout::from_data_layout(&self.mcg.module.data_layout())
    }

    /// `sizeof(st)` as an `i64` **literal**, for the allocators that take a
    /// byte count.
    ///
    /// `StructRepr::size_of()` is a constant *expression* (`ptrtoint (ptr
    /// getelementptr (%T, ptr null, i32 1) to i64)`): correct, but it survives
    /// where no folding pass runs (`-O0`) and answers `None` to
    /// `Int::zero_extended`, so every consumer gating on a known count declines
    /// (`emit_libc_malloc`'s `dereferenceable_or_null(N)` attached for an array,
    /// dropped for a struct, by spelling alone). [`AbiLayout::abi_size`] is the
    /// value that expression evaluates to, in a better spelling.
    ///
    /// `size_of()` still runs as the *sizedness* check, since `TargetData` may
    /// not be asked the size of an opaque type.
    pub(crate) fn struct_alloc_size_i64(
        &self,
        st: StructRepr<'ctx>,
    ) -> Result<Int<'ctx>, CodegenError> {
        self.type_alloc_size_i64(st.into())
            .ok_or_else(|| internal_err(msg::runtime_alloc_size_unknown(st)))
    }

    /// `getTypeAllocSize(ty)` as an `i64` literal, `None` when `ty` is unsized;
    /// the primitive under [`Self::struct_alloc_size_i64`].
    ///
    /// Also the answer where the size is a *factor* of a byte count, an array's
    /// element storage type: with a constant-expression factor the product
    /// answers `None` to `Int::zero_extended`, so the overflow check and the
    /// `dereferenceable_or_null` decline for a composite element and attach for
    /// a scalar one, a difference of spelling and not of what is known.
    pub(crate) fn type_alloc_size_i64(&self, ty: Repr<'ctx>) -> Option<Int<'ctx>> {
        // Sizedness is the type's own question; the oracle answers the value.
        if !ty.is_sized() {
            return None;
        }
        let bytes = self.abi_layout().abi_size(ty);
        Some(
            self.types()
                .int(IntBits::B64)
                .const_bits(bytes, SignFill::Zeroed),
        )
    }
}
