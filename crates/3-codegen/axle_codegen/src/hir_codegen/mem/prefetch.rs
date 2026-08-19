//! Lowering `HirExprKind::Prefetch` — address the place, hand it to the
//! kernel, yield nothing.
//!
//! # Pipeline role
//!
//! Sema decided *whether* to prefetch and *what address*: the node exists only
//! where `hir_passes::gather_prefetch` minted it, and its child is the place
//! expression that pass built, with the lookahead already clamped into the
//! receiver's own range. Nothing here re-derives any of that (CONV-001) — this
//! addresses the place and calls the intrinsic.
//!
//! # Why the address is computed unchecked
//!
//! A prefetch of an out-of-range address is architecturally a no-op: the
//! hardware drops it. Emitting a bounds guard would therefore spend a compare
//! and a branch, per iteration, to prevent nothing — and the branch is the one
//! cost that would eat the win the prefetch exists for. What keeps the address
//! sane is the clamp the minting pass applies; this reads the place the way an
//! address-of does, with the guard policy sema stamped.

use inkwell::values::BasicValueEnum;

use axle_codegen_kernel::{get_or_declare_fn, PrefetchLocality, PrefetchSpec};
use axle_hir::{HirExpr, HirExprKind};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::{mem, ProgramCodegen};

/// Emit the prefetch and answer the unit placeholder.
///
/// # Errors
/// [`CodegenError`] when the place is not an indexed access — the only shape
/// the minting pass produces, so a different one means the node was built by
/// something that did not go through it.
pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    place: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let HirExprKind::Index(ix) = &place.kind else {
        return Err(internal_err(msg::PREFETCH_PLACE_IS_NOT_AN_ELEMENT));
    };

    let access = mem::IndexAccess::unchecked(cg, &ix.receiver, &ix.idx);
    let plan = mem::GepPlan::hint(
        crate::labels::LL_PREFETCH_TMP,
        crate::labels::LL_PREFETCH_IDX,
    );
    let addr = mem::compute_index_gep(cg, access, plan)?;

    // `Low` keeps the line in the last level only. The access this anticipates
    // is a gather: the line is read once and the next index lands elsewhere, so
    // asking for a place in every level would evict the lines that *are* reused.
    let spec = PrefetchSpec::read_data(PrefetchLocality::Low);
    let fty = cg.ir().prefetch_intrinsic_type();
    let intrinsic = get_or_declare_fn(&cg.mcg.module, crate::labels::LL_INTR_PREFETCH, fty)?;
    cg.ir().prefetch(intrinsic, addr, spec)?;

    Ok(cg.unit_placeholder())
}
