//! `arr[i]` read path — loads the element through the shared GEP
//! dispatcher ([`super::gep::compute_index_gep`]) and consults the
//! per-block store-forwarding cache so a repeated read of the same
//! SSA GEP skips the load.

use axle_hir::HirType;

use axle_codegen_kernel::ir::Value;

use super::gep;
use super::plan::GepPlan;
use crate::error::CodegenError;
use crate::hir_codegen::optimization::tbaa::AliasTag;
use crate::hir_codegen::{array_storage, ProgramCodegen};
use crate::labels;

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
    access: gep::IndexAccess<'_>,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let plan = GepPlan::read(labels::LL_ARR_TMP, labels::LL_INDEX_GEP);
    let addr = gep::compute_index_gep(cg, access, plan)?;
    let gep = addr.ptr();
    if let Some(forwarded) = cg.cached_gep_value(gep) {
        return array_storage::narrow_to_hir(cg, forwarded, result_ty);
    }
    // The width comes from the address, which took it from the `ElemGep` the
    // GEP was computed through. Deriving it a second time off `result_ty` here
    // was two answers to one question — they agreed, and nothing said they had
    // to. The `!range` the HIR element type implies (Bool → i8 `[0,2)`, Char →
    // i32 `[0,0x110000)`) is `load_with`'s to attach, so this site states no
    // bound of its own — and none is attached at all where the tag says the
    // bytes may hold anything.
    //
    // A declared array's element holds the element type; a raw pointer's does
    // not, `p[i]` being `*(p + i)` written the other way round — nor does one
    // whose receiver is itself reached through a pointer, `(*p).xs[i]`.
    let tag = AliasTag::of_read(access.receiver);
    let raw = cg.load_with(addr, result_ty, labels::LL_IDX_LOAD, tag)?;
    // Seed the forwarding cache so a second read of the same SSA
    // GEP in the same block hits without going through the load.
    // Use the load-side seeder which doesn't invalidate the entries
    // for unrelated GEPs — reads don't change memory.
    cg.seed_gep_value_from_load(gep, raw);
    array_storage::narrow_to_hir(cg, raw, result_ty)
}
