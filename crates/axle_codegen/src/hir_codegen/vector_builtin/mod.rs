//! Lowering for [`axle_hir::HirCallTarget::VectorBuiltin`].
//!
//! Sema's `vector_builtin` dispatch resolves the surface forms
//! `f32x8.splat(0.0)`, `v.fma(a, b, c)`, `v.sum()`, `f32x8(1.0, …)`,
//! `f64x4.load(buf, i)`, etc. into one HIR call carrying a
//! `(elem, lanes, op)` triple. This module consumes that triple and
//! emits the matching LLVM vector IR via `inkwell`.
//!
//! # Layout
//!
//! Split by op family so adding a new op (e.g. `gather`) lands in a
//! single small file:
//!
//! - [`splat`]  — `Splat`, `LiteralConstruct` (lane-broadcast family)
//! - [`fma`]    — `Fma` (with runtime trampoline for the four wired
//!   shapes; LLVM intrinsic fallback otherwise)
//! - [`reduce`] — `Sum` / `Max` / `Min` (horizontal reductions)
//! - [`memory`] — `Load` / `Store` (typed `<NxT>` access at align 1)
//! - [`blend`]  — `Select` / `Shuffle`
//!
//! # Mapping
//!
//! | HIR `VectorOp` | LLVM emitted |
//! |---|---|
//! | `Splat` | `insertelement undef, v, 0` + `shufflevector` zero-mask |
//! | `Fma` | runtime trampoline (4 shapes) or `llvm.fma.vNfM` |
//! | `Sum` | runtime trampoline (float, 4 shapes) or `llvm.vector.reduce.{fadd,add}` |
//! | `Max` / `Min` | runtime trampoline (float, 4 shapes) or `llvm.vector.reduce.{fmax,fmin,smax,smin}` |
//! | `Load` / `Store` | typed `<NxT>` load/store via `compute_index_gep`, `align=1` |
//! | `Select` | `icmp ne 0` on mask → `select <NxT>` |
//! | `Shuffle` | `shufflevector` (mask must be a const vector — sema enforces) |
//! | `LiteralConstruct` | `insertelement` chain (one per lane) |
//!
//! # Conventions
//!
//! - LLVM SSA labels go through [`crate::labels::LL_VEC_*`] — never
//!   hand-typed strings, mirroring the `check_no_inline_ll_label.sh`
//!   watchdog.
//! - Intrinsic names go through `ll_*_intrinsic` factories at
//!   [`crate::labels`].
//! - The lane LLVM type is obtained via
//!   [`crate::hir_codegen::types::HirTypeMapper::map`] on the
//!   `HirType::Vec` shape — no hand-rolled `vec_type(lanes)` inside
//!   this module either.
//! - Lane scalar name (`"f32"`, `"i64"`, …) comes from
//!   [`axle_hir::VectorElem::name`] / `vec_type_name` — never
//!   re-derived locally.

mod blend;
mod fma;
mod memory;
mod reduce;
mod splat;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use axle_hir::{HirExpr, HirNodeId, HirType, VectorElem, VectorOp};
use inkwell::types::VectorType;
use inkwell::values::BasicValueEnum;

/// Dispatch entry consumed by `super::expr::calls::lower_call`.
///
/// `_result_ty` and `_expr_id` are passed through for parity with the
/// other `HirCallTarget` arms but the lowering for each `VectorOp`
/// re-derives the result LLVM type from `(elem, lanes, op)` directly.
pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: VectorElem,
    lanes: u32,
    op: VectorOp,
    args: &[HirExpr],
    _result_ty: &HirType,
    _expr_id: HirNodeId,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match op {
        VectorOp::Splat => splat::lower_splat(cg, elem, lanes, args),
        VectorOp::LiteralConstruct => splat::lower_literal_construct(cg, elem, lanes, args),
        VectorOp::Fma => fma::lower_fma(cg, elem, lanes, args),
        VectorOp::Sum => reduce::lower_sum(cg, elem, lanes, args),
        VectorOp::Max => reduce::lower_reduce_minmax(cg, elem, lanes, args, /*is_max=*/ true),
        VectorOp::Min => reduce::lower_reduce_minmax(cg, elem, lanes, args, /*is_max=*/ false),
        VectorOp::Load => memory::lower_load(cg, elem, lanes, args),
        VectorOp::Store => memory::lower_store(cg, elem, lanes, args),
        VectorOp::Select => blend::lower_select(cg, elem, lanes, args),
        VectorOp::Shuffle => blend::lower_shuffle(cg, elem, lanes, args),
    }
}

/// `(elem, lanes)` shapes whose FMA + reduction kernels live in
/// `axle_runtime::simd_dispatch`. For these we route through the
/// CPU-dispatched runtime trampoline; for any other shape we keep
/// emitting the inline LLVM intrinsic (LLVM legalises it per the
/// host's compile-time `target-features`).
pub(super) fn has_runtime_kernel(elem: VectorElem, lanes: u32) -> bool {
    matches!(
        (elem, lanes),
        (VectorElem::F32, 4) | (VectorElem::F32, 8) | (VectorElem::F64, 2) | (VectorElem::F64, 4)
    )
}

/// Materialise the `<lanes x elem>` LLVM type via the canonical
/// `HirTypeMapper` route — keeps every `Vec` going through one
/// lowering rule.
pub(super) fn vec_llvm_ty<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    elem: VectorElem,
    lanes: u32,
) -> Result<VectorType<'ctx>, CodegenError> {
    let ty = HirType::Vec {
        elem: Box::new(elem.to_hir_type()),
        lanes,
    };
    let mapped = cg.mcg.type_mapper.map(&ty)?;
    if !mapped.is_vector_type() {
        return Err(internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE));
    }
    Ok(mapped.into_vector_type())
}
