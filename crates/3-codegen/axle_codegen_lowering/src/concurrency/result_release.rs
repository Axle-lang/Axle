//! The release pair the runtime takes for a result nobody consumes: a machine
//! creation and every launch door that hands a value to a handle pass it.

use axle_common::IntBits;
use axle_hir_core::verdict::SlotDropKind;

use axle_codegen_llvm_kernel::ir::{Int, Pointer};

use crate::alloc::dtor;
use crate::error::CodegenError;
use crate::ProgramCodegen;

/// The `SLOT_DROP_*` discriminant of `release` and the class destructor beside
/// it, null when there is none.
pub(super) fn result_release_args<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    release: Option<SlotDropKind>,
) -> Result<(Int<'ctx>, Pointer<'ctx>), CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let kind = cg.ir().const_exact(
        i64_ty,
        i128::from(SlotDropKind::abi_discriminant_of(release)),
    )?;
    let result_dtor =
        dtor::fn_ptr_or_null(cg, release.and_then(SlotDropKind::class), cg.pointer_type())?;
    Ok((kind, result_dtor))
}
