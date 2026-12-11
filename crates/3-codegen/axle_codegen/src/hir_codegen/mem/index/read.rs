//! `arr[i]` read path: loads the element through the shared GEP dispatcher and
//! consults the per-block store-forwarding cache so a repeated read of the same
//! SSA GEP skips the load.

use axle_hir::{AccessBytes, HirType};

use axle_codegen_llvm_kernel::ir::Value;

use super::gep;
use super::plan::GepPlan;
use crate::error::CodegenError;
use crate::hir_codegen::optimization::tbaa::AliasTag;
use crate::hir_codegen::{array_storage, ProgramCodegen};
use crate::labels;

/// `arr[i]`: the GEP shape comes from `receiver.ty`, then the element is loaded.
///
/// When the same SSA GEP was just written in this block with no aliasing event
/// since, the value in flight is reused; it is storage-shaped, so it goes through
/// `narrow_to_hir` like a real load.
pub(in crate::hir_codegen) fn index<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    access: gep::IndexAccess<'_>,
    bytes: AccessBytes,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let plan = GepPlan::read(labels::LL_ARR_TMP, labels::LL_INDEX_GEP);
    let addr = gep::compute_index_gep(cg, access, plan)?;
    let gep = addr.ptr();
    if let Some(forwarded) = cg.cached_gep_value(gep) {
        return array_storage::narrow_to_hir(cg, forwarded, result_ty);
    }
    // The width comes from the address; `load_with` attaches the `!range` the
    // element type implies (Bool, Char).
    let tag = AliasTag::of(bytes);
    let raw = cg.load_with(addr, result_ty, labels::LL_IDX_LOAD, tag)?;
    // A read changes no memory, so unrelated cache entries stay.
    cg.seed_gep_value_from_load(gep, raw);
    array_storage::narrow_to_hir(cg, raw, result_ty)
}
