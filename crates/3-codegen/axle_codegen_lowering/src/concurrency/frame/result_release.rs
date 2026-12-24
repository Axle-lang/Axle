//! The release pair the runtime takes for a result nobody consumes: a machine
//! creation and every launch door that hands a value to a handle pass it.

use axle_hir_core::verdict::SlotDropKind;

use axle_codegen_llvm_kernel::ir::{Int, Pointer};

use crate::alloc::dtor;
use crate::error::CodegenError;
use crate::ProgramCodegen;

/// How the runtime releases a value nobody consumes: the two words a creation
/// and a launch door take side by side.
pub(in super::super) struct ReleaseWords<'ctx> {
    /// The `SLOT_DROP_*` discriminant.
    pub(in super::super) kind: Int<'ctx>,
    /// The class destructor, null when the kind needs none.
    pub(in super::super) destructor: Pointer<'ctx>,
}

impl<'ctx> ReleaseWords<'ctx> {
    /// The words of `release`; `None` is the kind that releases nothing.
    pub(in super::super) fn of(
        cg: &ProgramCodegen<'ctx, '_>,
        release: Option<SlotDropKind>,
    ) -> Result<Self, CodegenError> {
        let destructor =
            dtor::fn_ptr_or_null(cg, release.and_then(SlotDropKind::class), cg.pointer_type())?;
        Ok(Self {
            kind: cg
                .ir()
                .const_i64(SlotDropKind::abi_discriminant_of(release)),
            destructor,
        })
    }
}
