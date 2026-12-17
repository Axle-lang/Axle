//! `Gather` — the lanes `buf[i0]`, `buf[i1]`, … of one fixed-size buffer.
//!
//! Sema built the op from a literal vector list
//! (`hir_passes::idioms::gather_literal`) and stamped the buffer's constant
//! element count on the call.
//! Codegen guards every lane against that count, in lane order, through the
//! helper a scalar `buf[i]` uses, then reads the lanes one of two ways:
//!
//! | Function's tier | Lowers to |
//! |---|---|
//! | `X86V3`, `X86V4`, or a build whose target has AVX2 | `llvm.masked.gather` over the vector of lane addresses, every lane on |
//! | anything else | one element load and one `insertelement` per lane |
//!
//! Both read the same addresses after the same guards, so the answer cannot
//! depend on the tier. The guards come first on both paths: a lane out of range
//! traps before any element is read, as the list written lane by lane would.

use axle_common::IntBits;
use axle_hir_core::vector::VectorShape;
use axle_hir_core::verdict::{BoundsCheckPolicy, HirLenSource, IndexSignedness};

use axle_hir::expr::HirExpr;
use axle_hir::program::TierFeature;

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Pointer, Value};
use axle_codegen_llvm_kernel::widths::SignFill;

use super::memory::settle_lane_access;
use crate::error::{internal_err, msg, CodegenError};
use crate::mem::{compute_index_gep, GepPlan, IndexAccess};
use crate::vector_builtins::{call_intrinsic, vec_llvm_ty, LaneBuffer, ProgramCodegen};
use crate::{labels, read};

/// The alignment operand of `llvm.masked.gather`: the least a lane address
/// guarantees. The operand is a floor on what the access may assume, and no
/// gather instruction reads it, so stating more would claim what a buffer
/// reached at a free index does not promise.
const GATHER_ALIGNMENT_OPERAND: u64 = 1;

/// How a gather's lanes are read, by what the function's target executes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::vector_builtins) enum GatherForm {
    /// One `llvm.masked.gather`, which the target selects a gather instruction
    /// for.
    Intrinsic,
    /// One load and one insertion per lane.
    LaneLoads,
}

impl GatherForm {
    /// The form the current function's tier allows: a body sema stamped
    /// [`TargetTier::X86V3`] or [`TargetTier::X86V4`] has AVX2 whatever the
    /// build's own level, since only a host of that level ever enters it.
    ///
    /// [`TargetTier::X86V3`]: axle_hir::program::TargetTier::X86V3
    /// [`TargetTier::X86V4`]: axle_hir::program::TargetTier::X86V4
    pub(in crate::vector_builtins) fn of_current_function(cg: &ProgramCodegen<'_, '_>) -> Self {
        let target_has_gather =
            read::function::current_target_tier(cg).may_use(TierFeature::Avx2, &cg.opts.simd);

        match target_has_gather {
            true => GatherForm::Intrinsic,
            false => GatherForm::LaneLoads,
        }
    }
}

/// `gather(buf, i0, …, i{L-1})` — args `[buf, i0, …, i{L-1}]`, `buffer` the
/// call's stamped count and alias verdict.
pub(in crate::vector_builtins) fn lower_gather<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
    buffer: LaneBuffer,
) -> Result<Value<'ctx>, CodegenError> {
    let Some((receiver, indices)) = args.split_first() else {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    };

    if indices.len() != shape.lanes as usize {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }

    if !matches!(buffer.len_source, HirLenSource::Const(_)) {
        return Err(internal_err(msg::GATHER_BUFFER_COUNT_NOT_CONSTANT));
    }

    let mut addresses = Vec::with_capacity(indices.len());
    for idx in indices {
        let access = IndexAccess {
            receiver,
            idx,
            // The verdicts of an index nothing proved: a lane index is an
            // argument of the builtin, which carries no stamp of its own.
            idx_signedness: IndexSignedness::Signed,
            check: BoundsCheckPolicy::Checked,
            len_source: buffer.len_source,
        };

        let plan = GepPlan::read(labels::LL_VEC_GEP, labels::LL_VEC_GATHER_GEP);
        addresses.push(compute_index_gep(cg, access, plan)?.ptr());
    }

    match GatherForm::of_current_function(cg) {
        GatherForm::Intrinsic => gather_intrinsic(cg, shape, &addresses),
        GatherForm::LaneLoads => lane_loads(cg, shape, &addresses, buffer),
    }
}

/// `llvm.masked.gather` over the lane addresses, every lane enabled and none
/// read from a pass-through.
pub(in crate::vector_builtins) fn gather_intrinsic<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    addresses: &[Pointer<'ctx>],
) -> Result<Value<'ctx>, CodegenError> {
    let vec_ty = vec_llvm_ty(cg, shape)?;
    let unbuildable = || internal_err(msg::GATHER_ADDRESS_VECTOR_UNBUILDABLE);
    let address_ty = cg
        .types()
        .vector(cg.types().pointer(), shape.lanes)
        .ok_or_else(unbuildable)?;
    let flag_ty = cg.types().bool();
    let mask_ty = cg
        .types()
        .vector(flag_ty, shape.lanes)
        .ok_or_else(unbuildable)?;
    let index_ty = cg.types().int(IntBits::B32);

    let mut pointers = address_ty.poison();
    for (lane, address) in addresses.iter().enumerate() {
        let at = cg.ir().const_bits(index_ty, lane as u64, SignFill::Zeroed);
        pointers =
            cg.ir()
                .insert_element(pointers, *address, at, labels::LL_VEC_GATHER_ADDRESSES)?;
    }

    let enabled = cg.ir().const_bits(flag_ty, 1, SignFill::Zeroed);
    let mask = mask_ty.try_splat(enabled)?;
    let alignment = cg
        .ir()
        .const_bits(index_ty, GATHER_ALIGNMENT_OPERAND, SignFill::Zeroed);

    let call_args = CallArgs::new()
        .and(pointers)
        .and(alignment)
        .and(mask)
        .and(vec_ty.poison());
    let name = labels::ll_masked_gather_intrinsic(shape.lanes, shape.elem.bit_tag());
    let site = call_intrinsic(cg, &name, &call_args, vec_ty.into(), labels::LL_VEC_GATHER)?;
    downcast::call_site_basic(site).ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_NO_BASIC_VALUE))
}

/// One element load per lane, inserted in lane order, for a target with no
/// gather instruction. The guards already ran, so the loads carry none.
fn lane_loads<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    addresses: &[Pointer<'ctx>],
    buffer: LaneBuffer,
) -> Result<Value<'ctx>, CodegenError> {
    let vec_ty = vec_llvm_ty(cg, shape)?;
    let index_ty = cg.types().int(IntBits::B32);
    let mut gathered = vec_ty.poison();

    for (lane, address) in addresses.iter().enumerate() {
        let loaded = cg
            .ir()
            .load(vec_ty.element(), *address, labels::LL_VEC_GATHER_LANE)?;
        let access = loaded
            .instruction()
            .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_NO_BASIC_VALUE))?;
        settle_lane_access(cg, shape, access, buffer.bytes)?;
        let at = cg.ir().const_bits(index_ty, lane as u64, SignFill::Zeroed);
        gathered = cg
            .ir()
            .insert_element(gathered, loaded, at, labels::LL_VEC_LITERAL)?;
    }

    Ok(gathered.into())
}
