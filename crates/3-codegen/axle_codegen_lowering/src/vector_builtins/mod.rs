//! Lowering for [`axle_hir::expr::HirCallTarget::VectorBuiltin`].
//!
//! Sema's `vector_builtins` dispatch resolves the surface forms
//! (`f32x8.splat(0.0)`, `v.fma(a, b, c)`, `v.sum()`, `f64x4.load(buf, i)`, …)
//! into one HIR call carrying a [`axle_hir_core::vector::VectorShape`] and a
//! [`axle_hir_core::vector::VectorOp`]; this module emits the matching LLVM vector IR
//! through the kernel's SIMD doors, one file per op family so a new op lands in
//! one small file.
//!
//! # Mapping
//!
//! | HIR `VectorOp` | LLVM emitted |
//! |---|---|
//! | `Splat` | `insertelement poison, v, 0` + `shufflevector` zero-mask |
//! | `Fma` | runtime trampoline (4 shapes, target without FMA) or `llvm.fma.vNfM` |
//! | `Sum` | float: the halving tree of `fadd` (`fold_lanes`); integer: `llvm.vector.reduce.add` |
//! | `Max` / `Min` | float: the halving tree of `a > b ? a : b` / `<`; integer: `llvm.vector.reduce.{s,u}{max,min}` |
//! | `Load` / `Store` | typed `<NxT>` load/store via `compute_index_gep`, element-aligned |
//! | `Select` | `icmp ne 0` on mask → `select <NxT>` |
//! | `Shuffle` | `shufflevector` (mask must be a const vector — sema enforces) |
//! | `LiteralConstruct` | `insertelement` chain (one per lane) |
//! | `Eq` / `Lt` / `Gt` | `icmp eq` / `{s,u}lt` / `{s,u}gt` or `fcmp oeq` / `olt` / `ogt`, then `sext` to the integer mask |
//! | `Movemask` / `EqMovemask` | `icmp slt v, 0` (or the fused `icmp eq`) → bitcast `<N x i1>` to `iN` → `zext` to the mask word |
//! | `Extract` / `Insert` | `extractelement` / `insertelement` at a const lane |
//! | `Convert` / `Saturate` / `Reinterpret` | integer: `sext` / `zext` / `trunc`, or the same bits at an equal width; int → float `sitofp` / `uitofp`; float → float `fpext` / `fptrunc`; float → int `llvm.fptosi.sat` / `fptoui.sat`; `{s,u}max`+`{s,u}min` then `trunc`; `bitcast` |
//! | `Permute` | two-source `shufflevector` whose mask length is the result's lane count |
//! | `LaneMin` … `PopCount` | `llvm.{s,u}{min,max}`, `llvm.abs`, `llvm.{s,u}{add,sub}.sat`, `llvm.ctlz`, `llvm.ctpop` |
//! | `MulHigh` / `DotPairs` | widened `mul` + high half; widened `mul` + even/odd `shufflevector` + `add` |
//! | `StoreCompressed` | `llvm.masked.compressstore` |
//! | `Gather` | per-lane guard, then `llvm.masked.gather` where the function's tier has AVX2, else a load and `insertelement` per lane |
//! | `GatherAddresses` | `inttoptr` per lane, then `llvm.masked.gather` where the function's tier has AVX2, else an unaligned load and `insertelement` per lane; no guard |
//! | `LoadInterleaved` | one `<stride * lanes x T>` load at the index, then a `shufflevector` that keeps member `member` of each record |
//!
//! # Conventions
//!
//! - SSA labels go through `crate::labels::LL_VEC_*` and intrinsic names
//!   through the `ll_*_intrinsic` factories, never hand-typed strings.
//! - The lane LLVM type comes from
//!   [`crate::types::HirTypeMapper::map`] on the `HirType::Vec`
//!   shape, with no hand-rolled `vec_type(lanes)`.
//! - The lane scalar name (`"f32"`, `"i64"`, …) comes from
//!   [`axle_hir_core::vector::VectorElem::name`] / `VectorShape::name`, never re-derived.

mod blend;
mod cmp;
mod convert;
mod extract;
mod float_lanes;
mod fma;
mod gather;
mod gather_raw;
mod insert;
mod interleaved;
mod lanewise;
mod mask;
mod memory;
mod reduce;
mod runtime_kernel;
mod splat;

use axle_hir_core::vector::{VectorOp, VectorShape};
use axle_hir_core::verdict::{AccessBytes, HirLenSource};

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::ir::{CallSite, Value};
use axle_codegen_llvm_kernel::types::{Repr, VectorRepr};
use axle_codegen_llvm_kernel::{downcast, module};

use self::float_lanes::FloatLane;
use self::interleaved::RecordMember;
use self::lanewise::LaneIntrinsic;
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};

/// What sema stamped on the call about the buffer a `load` / `store` /
/// `storeCompressed` addresses through `args[0]`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LaneBuffer {
    /// What the lanes may claim about the buffer's bytes.
    pub bytes: AccessBytes,
    /// Where the buffer's element count comes from.
    pub len_source: HirLenSource,
}

/// Dispatch entry consumed by `super::expr::calls::lower_call`. `buffer` is the
/// call's stamped verdict on the buffer a `load` / `store` addresses.
pub(crate) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    op: VectorOp,
    args: &[HirExpr],
    buffer: LaneBuffer,
) -> Result<Value<'ctx>, CodegenError> {
    match op {
        VectorOp::Splat => splat::lower_splat(cg, shape, args),
        VectorOp::LiteralConstruct => splat::lower_literal_construct(cg, shape, args),
        VectorOp::Fma => fma::lower_fma(cg, shape, args),
        VectorOp::Sum => reduce::lower_sum(cg, shape, args),
        VectorOp::Max => reduce::lower_reduce_minmax(cg, shape, args, reduce::Extremum::Max),
        VectorOp::Min => reduce::lower_reduce_minmax(cg, shape, args, reduce::Extremum::Min),
        VectorOp::Load => memory::lower_load(cg, shape, args, buffer),
        VectorOp::Store => memory::lower_store(cg, shape, args, buffer),
        VectorOp::Select => blend::lower_select(cg, shape, args),
        VectorOp::Shuffle => blend::lower_shuffle(cg, shape, args),
        VectorOp::Eq => cmp::lower_compare(cg, shape, args, cmp::LaneRelation::Equal),
        VectorOp::Lt => cmp::lower_compare(cg, shape, args, cmp::LaneRelation::Less),
        VectorOp::Gt => cmp::lower_compare(cg, shape, args, cmp::LaneRelation::Greater),
        VectorOp::Movemask => mask::lower_movemask(cg, shape, args),
        VectorOp::EqMovemask => mask::lower_eq_movemask(cg, shape, args),
        VectorOp::Extract => extract::lower_extract(cg, shape, args),
        VectorOp::Insert => insert::lower_insert(cg, shape, args),
        VectorOp::Convert { to } => convert::lower_convert(cg, shape, to, args),
        VectorOp::Saturate { to } => convert::lower_saturate(cg, shape, to, args),
        VectorOp::Reinterpret { to } => convert::lower_reinterpret(cg, to, args),
        VectorOp::Permute { lanes } => blend::lower_permute(cg, shape, lanes, args),
        VectorOp::LaneMin => match shape.elem.is_float() {
            true => float_lanes::lower_extremum(cg, args, reduce::Extremum::Min),
            false => lanewise::lower_intrinsic(cg, op, shape, args, LaneIntrinsic::Min),
        },
        VectorOp::LaneMax => match shape.elem.is_float() {
            true => float_lanes::lower_extremum(cg, args, reduce::Extremum::Max),
            false => lanewise::lower_intrinsic(cg, op, shape, args, LaneIntrinsic::Max),
        },
        VectorOp::Abs => match shape.elem.is_float() {
            true => float_lanes::lower_unary(cg, shape, args, FloatLane::Abs),
            false => lanewise::lower_intrinsic(cg, op, shape, args, LaneIntrinsic::Abs),
        },
        VectorOp::Sqrt => float_lanes::lower_unary(cg, shape, args, FloatLane::Sqrt),
        VectorOp::Floor => float_lanes::lower_unary(cg, shape, args, FloatLane::Floor),
        VectorOp::Ceil => float_lanes::lower_unary(cg, shape, args, FloatLane::Ceil),
        VectorOp::Trunc => float_lanes::lower_unary(cg, shape, args, FloatLane::Trunc),
        VectorOp::Round => float_lanes::lower_unary(cg, shape, args, FloatLane::Round),
        VectorOp::AddSaturating => {
            lanewise::lower_intrinsic(cg, op, shape, args, LaneIntrinsic::AddSaturating)
        }
        VectorOp::SubSaturating => {
            lanewise::lower_intrinsic(cg, op, shape, args, LaneIntrinsic::SubSaturating)
        }
        VectorOp::LeadingZeros => {
            lanewise::lower_intrinsic(cg, op, shape, args, LaneIntrinsic::LeadingZeros)
        }
        VectorOp::PopCount => {
            lanewise::lower_intrinsic(cg, op, shape, args, LaneIntrinsic::PopCount)
        }
        VectorOp::MulHigh => lanewise::lower_mul_high(cg, shape, args),
        VectorOp::DotPairs => lanewise::lower_dot_pairs(cg, shape, args),
        VectorOp::StoreCompressed => memory::lower_store_compressed(cg, shape, args, buffer),
        VectorOp::Gather => gather::lower_gather(cg, shape, args, buffer),
        VectorOp::GatherAddresses => gather_raw::lower_gather_addresses(cg, shape, args),
        VectorOp::LoadInterleaved { stride, member } => {
            let record = RecordMember {
                stride: u32::from(stride),
                member: u32::from(member),
            };
            interleaved::lower_load_interleaved(cg, shape, record, args, buffer)
        }
    }
}

/// Declare the `llvm.*` intrinsic at the signature its arguments and `answers`
/// imply, and call it. Shared by the FMA and reduction lowerings so the
/// declared return cannot drift off the lane type at one site.
fn call_intrinsic<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    intrinsic: &str,
    args: &CallArgs<'ctx>,
    answers: Repr<'ctx>,
    label: &str,
) -> Result<CallSite<'ctx>, CodegenError> {
    let func = module::get_or_declare_fn(&cg.mcg.module, intrinsic, args.fn_type(answers)?)?;
    Ok(cg.ir().call(func, args, label)?)
}

/// The `<lanes x elem>` LLVM type, through the one `HirTypeMapper` rule every
/// `Vec` takes.
pub(super) fn vec_llvm_ty<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
) -> Result<VectorRepr<'ctx>, CodegenError> {
    let mapped = cg.mcg.type_mapper.map(&shape.vec())?;
    downcast::expect_vector_type(mapped, msg::VEC_BUILTIN_SHAPE_MAPS_TO_AN_LLVM_VECTOR_TYPE)
        .map_err(|_| internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE))
}

#[cfg(test)]
mod gather_raw_tests;
#[cfg(test)]
mod gather_tests;
#[cfg(test)]
mod memory_tests;
