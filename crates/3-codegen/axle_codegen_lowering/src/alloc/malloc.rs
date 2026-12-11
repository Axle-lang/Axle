//! The heap path's two `malloc` doors, the one choke point every heap
//! allocation of a known size goes through.
//!
//! Entry: a byte count and the alignment proof it was sized under, or a
//! struct type whose size is read off the layout oracle. Exit: a pointer from
//! the checked allocator carrying the `align` and, for a constant size,
//! `dereferenceable_or_null(N)` attributes LLVM needs to hoist a load through
//! it.

use axle_common::abi::symbol;
use axle_common::limits::ALLOCATION_ALIGN;

use axle_codegen_llvm_kernel::annotate::ProvenAlignment;
use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::ir::{Int, Pointer};
use axle_codegen_llvm_kernel::types::StructRepr;

use crate::error::CodegenError;
use crate::ProgramCodegen;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// A checked `malloc(size_bytes)` carrying `align` (the proof from
    /// `layout::elem_alignment`) and, for a constant size,
    /// `dereferenceable_or_null(N)`. The one choke point of the heap path: a
    /// pointer with neither attribute is one LLVM will not hoist a load through.
    pub(crate) fn emit_libc_malloc(
        &mut self,
        size_bytes: Int<'ctx>,
        align: ProvenAlignment,
    ) -> Result<Pointer<'ctx>, CodegenError> {
        let malloc = self.declare_runtime(symbol::MALLOC)?;
        self.emit_checked_alloc(
            malloc,
            &CallArgs::new().and(size_bytes),
            align,
            size_bytes.zero_extended(),
        )
    }

    /// Heap storage for one `st`-typed value, shared by the `new T()` and
    /// spawn-thunk paths. The size is a literal
    /// ([`ProgramCodegen::struct_alloc_size_i64`]), which lets
    /// [`Self::emit_libc_malloc`] attach `dereferenceable_or_null(N)`.
    pub(crate) fn emit_struct_malloc(
        &mut self,
        st: StructRepr<'ctx>,
    ) -> Result<Pointer<'ctx>, CodegenError> {
        let size_i64 = self.struct_alloc_size_i64(st)?;
        // No element width applies, so claim what every allocator guarantees.
        self.emit_libc_malloc(size_i64, ProvenAlignment::claim(ALLOCATION_ALIGN)?)
    }
}
