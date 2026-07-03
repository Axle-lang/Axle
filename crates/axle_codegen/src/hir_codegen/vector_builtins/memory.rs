//! Memory ops: `Load` / `Store` — typed `<NxT>` access at `&buf[i]`
//! with `align=1`.
//!
//! Both reuse `crate::hir_codegen::mem::compute_index_gep` so static
//! (`T[N]`) and dynamic (`T[]`) backing storage are handled exactly
//! like a scalar `buf[i]` access. The forced `align 1` matches the
//! user-level contract — `f32x8.load(buf, i)` accepts arbitrary `i`,
//! so an aligned load would risk SIGSEGV on misaligned offsets.
//!
//! ## Unchecked-access contract (why `BoundsCheckPolicy::Elided`)
//!
//! Both ops pass `BoundsCheckPolicy::Elided` to `compute_index_gep`, so
//! no `axle_panic_oob` guard is emitted: a vector `load`/`store` reads or
//! writes `L` lanes from `i`, and a single-element bounds check against
//! `i` would be the wrong shape (it would not cover lanes `i+1..i+L`).
//! The absence of a guard is **not** a shape decision taken by codegen
//! (which would breach CONV-001) — it is an invariant of the builtin's
//! contract that the *emitting sema pass guarantees*:
//!
//! - A user-written `f32x8.load(buf, i)` is explicitly unchecked at the
//!   language level — the programmer owns keeping `i` in range.
//! - The `auto_vectorize` pass only rewrites a scalar store into this
//!   builtin once its `dst_bounds_proven_safe` predicate has proven the
//!   access in-bounds (`hi ≤ static_buf_count(dst)`), i.e. only where
//!   the original scalar store would *also* have been `Elided`. The pass
//!   leaves any loop whose runtime guard it cannot prove redundant
//!   scalar, so vectorising never drops a live `axle_panic_oob` trap.
//!
//! Reading `BoundsCheckPolicy::Elided` here therefore transcribes the
//! caller's verified precondition rather than deciding it.

use super::{vec_llvm_ty, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_codegen_kernel::expect_vector;
use axle_hir::{HirExpr, IndexSignedness, VectorShape};
use inkwell::values::BasicValueEnum;

/// `Tx<L>.load(buf, i)` — typed `<L x T>` load at `&buf[i]`.
pub(super) fn lower_load<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 2 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let buf = &args[0];
    let idx = &args[1];
    // `f32x8.load(buf, i)` reads L lanes from `i`; a single-element
    // bounds guard would be wrong, and the intrinsic is explicitly
    // unchecked. Always elide.
    let gep = crate::hir_codegen::mem::compute_index_gep(
        cg,
        buf,
        idx,
        IndexSignedness::default(),
        axle_hir::BoundsCheckPolicy::Elided,
        labels::LL_VEC_GEP,
        labels::LL_VEC_GEP,
    )?;
    let vec_ty = vec_llvm_ty(cg, shape)?;
    let loaded = cg.ir().load(vec_ty, gep, labels::LL_VEC_LOAD)?;
    // `build_load <NxT>` always produces a `VectorValue` whose
    // `.as_instruction()` is the backing `load` op. Override its
    // alignment to 1 — the user-level `f32x8.load(buf, i)` has no
    // alignment contract on `&buf[i]`.
    let inst = expect_vector(loaded, "vector builtin load produces a vector value")?
        .as_instruction()
        .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_NO_BASIC_VALUE))?;
    inst.set_alignment(1)
        .map_err(|_| internal_err(msg::VECTOR_BUILTIN_ALIGN_OVERRIDE_FAILED))?;
    Ok(loaded)
}

/// `Tx<L>.store(buf, i, v)` — typed `<L x T>` store at `&buf[i]`.
/// Returns `Unit` (lowered as the `i8` constant zero).
pub(super) fn lower_store<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    _shape: VectorShape,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 3 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let buf = &args[0];
    let idx = &args[1];
    let val_expr = &args[2];
    // Unchecked: `store(buf, i, v)` writes L lanes from `i` (see load).
    let gep = crate::hir_codegen::mem::compute_index_gep(
        cg,
        buf,
        idx,
        IndexSignedness::default(),
        axle_hir::BoundsCheckPolicy::Elided,
        labels::LL_VEC_GEP,
        labels::LL_VEC_GEP,
    )?;
    let val = cg.lower_expr(val_expr)?;
    let inst = cg.ir().store(gep, val)?;
    inst.set_alignment(1)
        .map_err(|_| internal_err(msg::VECTOR_BUILTIN_ALIGN_OVERRIDE_FAILED))?;
    // Store returns `Unit` — represented as the `i8` constant zero
    // so value-flow stays uniform with scalar statements.
    Ok(cg.context.i8_type().const_zero().into())
}
