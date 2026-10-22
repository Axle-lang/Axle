//! Lowering for [`axle_hir::HirCallTarget::VectorBuiltin`].
//!
//! Sema's `vector_builtins` dispatch resolves the surface forms
//! `f32x8.splat(0.0)`, `v.fma(a, b, c)`, `v.sum()`, `f32x8(1.0, …)`,
//! `f64x4.load(buf, i)`, etc. into one HIR call carrying a
//! [`axle_hir::VectorShape`] + a [`axle_hir::VectorOp`]. This module
//! consumes that pair and emits the matching LLVM vector IR through the
//! kernel's SIMD doors.
//!
//! # Layout
//!
//! One file per op family, so adding an op (e.g. `gather`) lands in a single
//! small file rather than reopening a shared dispatcher.
//!
//! # Mapping
//!
//! | HIR `VectorOp` | LLVM emitted |
//! |---|---|
//! | `Splat` | `insertelement undef, v, 0` + `shufflevector` zero-mask |
//! | `Fma` | runtime trampoline (4 shapes) or `llvm.fma.vNfM` |
//! | `Sum` | runtime trampoline (float, 4 shapes) or `llvm.vector.reduce.{fadd,add}` |
//! | `Max` / `Min` | runtime trampoline (float, 4 shapes) or `llvm.vector.reduce.{fmax,fmin,smax,smin}` |
//! | `Load` / `Store` | typed `<NxT>` load/store via `compute_index_gep`, element-aligned |
//! | `Select` | `icmp ne 0` on mask → `select <NxT>` |
//! | `Shuffle` | `shufflevector` (mask must be a const vector — sema enforces) |
//! | `LiteralConstruct` | `insertelement` chain (one per lane) |
//! | `Eq` / `Lt` / `Gt` | `icmp eq` / `{s,u}lt` / `{s,u}gt` or `fcmp oeq` / `olt` / `ogt`, then `sext` to the integer mask |
//! | `Convert` / `Saturate` / `Reinterpret` | `sext` / `zext` / `trunc`; `{s,u}max`+`{s,u}min` then `trunc`; `bitcast` |
//! | `Permute` | two-source `shufflevector` whose mask length is the result's lane count |
//! | `LaneMin` … `PopCount` | `llvm.{s,u}{min,max}`, `llvm.abs`, `llvm.{s,u}{add,sub}.sat`, `llvm.ctlz`, `llvm.ctpop` |
//! | `MulHigh` / `DotPairs` | widened `mul` + high half; widened `mul` + even/odd `shufflevector` + `add` |
//! | `StoreCompressed` | `llvm.masked.compressstore` |
//!
//! # Conventions
//!
//! - LLVM SSA labels go through [`crate::labels::LL_VEC_*`] — never
//!   hand-typed strings, mirroring the `inline-symbol-literal`
//!   watchdog.
//! - Intrinsic names go through `ll_*_intrinsic` factories at
//!   [`crate::labels`].
//! - The lane LLVM type is obtained via
//!   [`crate::hir_codegen::types::HirTypeMapper::map`] on the
//!   `HirType::Vec` shape — no hand-rolled `vec_type(lanes)` inside
//!   this module either.
//! - Lane scalar name (`"f32"`, `"i64"`, …) comes from
//!   [`axle_hir::VectorElem::name`] / `VectorShape::name` — never
//!   re-derived locally.

mod blend;
mod cmp;
mod convert;
mod extract;
mod fma;
mod insert;
mod lanewise;
mod mask;
mod memory;
mod reduce;
mod splat;

use axle_common::limits::SIMD_DISPATCH_SHAPES;
use axle_hir::{AccessBytes, HirExpr, VectorOp, VectorShape};

use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::ir::{CallSite, Value};
use axle_codegen_kernel::types::{Repr, VectorRepr};
use axle_codegen_kernel::{downcast, module};

use self::lanewise::LaneIntrinsic;
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};

/// Dispatch entry consumed by `super::expr::calls::lower_call`. Each per-op
/// lowering derives the result LLVM type from `shape` + `op`; `buffer_bytes`
/// is the call's stamped verdict on the buffer a `load` / `store` addresses.
pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    op: VectorOp,
    args: &[HirExpr],
    buffer_bytes: AccessBytes,
) -> Result<Value<'ctx>, CodegenError> {
    match op {
        VectorOp::Splat => splat::lower_splat(cg, shape, args),
        VectorOp::LiteralConstruct => splat::lower_literal_construct(cg, shape, args),
        VectorOp::Fma => fma::lower_fma(cg, shape, args),
        VectorOp::Sum => reduce::lower_sum(cg, shape, args),
        VectorOp::Max => reduce::lower_reduce_minmax(cg, shape, args, reduce::Extremum::Max),
        VectorOp::Min => reduce::lower_reduce_minmax(cg, shape, args, reduce::Extremum::Min),
        VectorOp::Load => memory::lower_load(cg, shape, args, buffer_bytes),
        VectorOp::Store => memory::lower_store(cg, shape, args, buffer_bytes),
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
        VectorOp::LaneMin => lanewise::lower_intrinsic(cg, op, shape, args, LaneIntrinsic::Min),
        VectorOp::LaneMax => lanewise::lower_intrinsic(cg, op, shape, args, LaneIntrinsic::Max),
        VectorOp::Abs => lanewise::lower_intrinsic(cg, op, shape, args, LaneIntrinsic::Abs),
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
        VectorOp::StoreCompressed => memory::lower_store_compressed(cg, shape, args),
    }
}

/// `(elem, lanes)` shapes whose FMA + reduction kernels live in
/// `axle_runtime::simd_dispatch`. For these we route through the
/// CPU-dispatched runtime trampoline; for any other shape we keep
/// emitting the inline LLVM intrinsic (LLVM legalises it per the
/// host's compile-time `target-features`).
///
/// The set is the single canonical list `axle_common::limits::SIMD_DISPATCH_SHAPES`
/// so that codegen and `axle_runtime`'s `define_fma_shape!` /
/// `define_reduce_shape!` registrations stay in lock-step. A shape
/// present here but absent from the runtime causes a link error; a shape
/// absent here but present in the runtime means the kernel is never
/// called — both are caught by keeping the list in one place.
pub(super) fn has_runtime_kernel(shape: VectorShape) -> bool {
    SIMD_DISPATCH_SHAPES
        .iter()
        .any(|(tag, lanes)| shape.elem.name() == *tag && shape.lanes == *lanes)
}

/// Whether a fused multiply-add on `shape` goes through the runtime-dispatched
/// kernel rather than inline.
///
/// Only when the shape has a kernel **and** the compiled target lacks FMA: with
/// FMA in the target, `llvm.fma` is one instruction per vector and the kernel
/// would add a spill of three operands, an indirect call and a reload for the
/// same answer. Both are single-rounding, so the choice never changes a result.
pub(super) fn fma_needs_runtime_kernel(cg: &ProgramCodegen<'_, '_>, shape: VectorShape) -> bool {
    has_runtime_kernel(shape) && !cg.opts.simd.has_fma
}

/// Declare the `llvm.*` intrinsic `intrinsic` at the signature its arguments
/// and `answers` imply, and call it.
///
/// Shared by the FMA and reduction lowerings: the steps between naming an
/// intrinsic and calling it are the same at each, and written out per site they
/// are one place per site for the declared return to drift off the lane type.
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

/// Materialise the `<lanes x elem>` LLVM type via the canonical
/// `HirTypeMapper` route — keeps every `Vec` going through one
/// lowering rule.
pub(super) fn vec_llvm_ty<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
) -> Result<VectorRepr<'ctx>, CodegenError> {
    let mapped = cg.mcg.type_mapper.map(&shape.vec())?;
    downcast::expect_vector_type(mapped, msg::VEC_BUILTIN_SHAPE_MAPS_TO_AN_LLVM_VECTOR_TYPE)
        .map_err(|_| internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE))
}
