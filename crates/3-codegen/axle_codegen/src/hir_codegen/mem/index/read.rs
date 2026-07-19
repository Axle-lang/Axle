//! `arr[i]` read path — loads the element through the shared GEP
//! dispatcher ([`super::gep::compute_index_gep`]) and consults the
//! per-block store-forwarding cache so a repeated read of the same
//! SSA GEP skips the load.

use super::gep;
use crate::error::CodegenError;
use crate::hir_codegen::optimization::range_md;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_hir::{HirExpr, HirType};
use inkwell::values::BasicValueEnum;

/// `arr[i]` — pick the GEP shape from `receiver.ty`.
///
/// Thin wrapper over [`super::gep::compute_index_gep`] that loads the
/// element. Read and write paths share the same dispatcher.
///
/// Before falling through to a real `load`, consults the per-block
/// GEP store-forwarding cache: when the same SSA GEP was just
/// written in this block and no aliasing event has happened since,
/// reuse the storage-typed value already in flight. The cached
/// value is storage-shaped (it was post-`widen_to_storage` at the
/// store site), so it's run through `narrow_to_hir` in lockstep
/// with the real-load path.
pub(in crate::hir_codegen) fn index<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    idx: &HirExpr,
    idx_signedness: axle_hir::IndexSignedness,
    check: axle_hir::BoundsCheckPolicy,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let gep = gep::compute_index_gep(
        cg,
        receiver,
        idx,
        idx_signedness,
        check,
        labels::LL_ARR_TMP,
        labels::LL_INDEX_GEP,
    )?;
    if let Some(forwarded) = cg.cached_gep_value(gep) {
        return crate::hir_codegen::array_storage::narrow_to_hir(cg, forwarded, result_ty);
    }
    let storage_ty = cg.mcg.type_mapper.array_elem_storage_type(result_ty)?;
    let raw = cg.typed_load(storage_ty, gep, result_ty, labels::LL_IDX_LOAD)?;
    // Attach the `!range` implied by the HIR element type (Bool → i8
    // [0,2) ; Char → i32 [0,0x110000)). The dispatcher is the single
    // source of bounds — bool/char are not hand-wired here.
    range_md::attach_for_hir_load(cg.context, raw, result_ty)?;
    // Seed the forwarding cache so a second read of the same SSA
    // GEP in the same block hits without going through the load.
    // Use the load-side seeder which doesn't invalidate the entries
    // for unrelated GEPs — reads don't change memory.
    cg.seed_gep_value_from_load(gep, raw);
    crate::hir_codegen::array_storage::narrow_to_hir(cg, raw, result_ty)
}
