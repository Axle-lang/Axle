//! Shared `arr[i]` GEP dispatcher — used by both the read path
//! ([`super::read::index`]) and the write path
//! (`assignment::lvalue_ptr` for `HirLValue::Index`) so the two can't
//! diverge. Picks the GEP shape from the receiver type, widens the
//! index to i64, emits the `Checked` bounds guard, and runs per-block
//! GEP/cast CSE.
//!
//! [`HirType::peel_array`] / [`HirType::peel_indexable`] are the
//! canonical type peelers the dispatch uses to pick the right GEP
//! shape.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_hir::HirExpr;
use inkwell::values::PointerValue;

/// Shared GEP computation for `arr[i]` — used by both the read
/// path ([`super::read::index`]) and the write path
/// ([`crate::hir_codegen::assignment::lvalue_ptr`] for
/// `HirLValue::Index`).
///
/// Dispatches on the HIR receiver type:
///
/// * Receiver peels to `Array<T, N>` → GEP `[0, i]` on source
///   type `[N x T]`.
/// * Receiver is any other pointer wrapper (`HeapOwned<T>`,
///   `HeapShared<T>`, `Borrow<T>`, `Nullable<T>`, `ArenaRef<T>`)
///   → GEP `[i]` on source type `T`.
///
/// Read and write share this dispatcher so the write path can't
/// diverge and emit a mismatched `[0, i]` GEP on a pointer-to-
/// scalar.
pub(in crate::hir_codegen) fn compute_index_gep<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    idx: &HirExpr,
    idx_signedness: axle_hir::IndexSignedness,
    check: axle_hir::BoundsCheckPolicy,
    tmp_label: &str,
    gep_label: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    use inkwell::types::AsTypeRef;
    use inkwell::values::AsValueRef;
    let idx_raw = cg.lower_expr(idx)?.into_int_value();
    // Widen the GEP index to i64 (the canonical pointer-arithmetic
    // width on x86-64). Without this, LLVM emits the GEP at the
    // source-typed i32 width and IndVarSimplify keeps the loop
    // induction narrow + sext'd, blocking SCEV-driven loop optimisations
    // and tipping the vectoriser cost model the wrong way (sieve
    // anti-pattern). clang/rust always emit i64 GEP indices.
    let i64_ty = cg.context.i64_type();
    let idx_val = if idx_raw.get_type() == i64_ty {
        idx_raw
    } else {
        // Pick `zext` when the index is provably non-negative
        // (typically a for-of induction tracked in
        // `BindingState::nonneg_locals`, or a literal `>= 0`),
        // `sext` otherwise. Both produce the same 64-bit value
        // for non-negative i32, but `zext` carries the
        // non-negativity onward so SCEV / IndVarSimplify see
        // the canonical unsigned shape.
        //
        // Per-block CSE on the cast itself keyed on the chosen
        // opcode + source SSA id (`arr[i] + brr[i]` reuses the
        // single extension across both GEPs).
        // The signedness comes from the sema-stamped
        // `HirIndexExpr.idx_signedness`; codegen reads the field rather
        // than matching on the HIR shape.
        let idx_is_nonneg = matches!(idx_signedness, axle_hir::IndexSignedness::KnownNonNeg);
        let cast_key = crate::hir_codegen::ctx::CastCacheKey {
            op_tag: if idx_is_nonneg {
                crate::hir_codegen::ctx::CastCacheKey::ZEXT
            } else {
                crate::hir_codegen::ctx::CastCacheKey::SEXT
            },
            src_id: idx_raw.as_value_ref() as u64,
            dst_width: 64,
        };
        if let Some(cached) = cg.cached_cast(cast_key) {
            cached.into_int_value()
        } else {
            let v = if idx_is_nonneg {
                cg.mcg
                    .builder
                    .build_int_z_extend(idx_raw, i64_ty, labels::LL_ZEXT)?
            } else {
                cg.mcg
                    .builder
                    .build_int_s_extend(idx_raw, i64_ty, labels::LL_SEXT)?
            };
            cg.record_cast(cast_key, v.into());
            v
        }
    };
    let ptr = super::receiver::receiver_base_ptr(cg, receiver, tmp_label)?;
    // Per-block GEP CSE — `arr[col] = arr[col] + arr[col-1]; if
    // arr[col] > …` would otherwise emit three identical
    // `getelementptr inbounds i32, ptr %buf, i32 %col`. Reuse the
    // first one across the same block when the operands match by
    // SSA identity. The cache key uses raw value-ref / type-ref
    // pointers; keeping any of those alive is the IR builder's
    // responsibility.
    // Recognise heap-backed arrays whose static element count is
    // known and emit a typed `[N x T] [0, i]` GEP instead of the flat
    // `T [i]` shape. Without the typed shape, LLVM's SCEV /
    // IndVarSimplify keep the loop induction at `i32 + sext` instead
    // of widening to `i64`, which trips the LoopVectorize cost model
    // into vectorising strided-store loops as N-way scatter — slower
    // than scalar on x86-64 even with AVX-512. clang and rustc both
    // reach the typed shape natively. The size is stamped on
    // `HirLocal::static_buf_count` by sema's `stmt::var_decl::lower`
    // when the init is `T[N]` / `T[N](v)` / `malloc<T>(N)` with a
    // const N; codegen reads the field directly through
    // `cg.current_local(...)`.
    let static_buf_count = match &receiver.kind {
        axle_hir::HirExprKind::Local(id) => cg.current_local(*id).and_then(|l| l.static_buf_count),
        _ => None,
    };
    // `peel_array` returns `Some` for both static `T[N]` and dynamic
    // `T[]` shapes. Only STATIC arrays sit inline in their parent
    // storage — they use the typed `[N x T] [0, i]` GEP. Dynamic
    // arrays lower to an opaque pointer (the heap buffer's address)
    // and must use the flat `T [i]` GEP through the element type;
    // emitting `[0 x T] [0, i]` here would walk a zero-sized array
    // and silently corrupt anything stored after the pointer slot.
    let direct_array = receiver.ty.peel_array().filter(|t| {
        matches!(
            t,
            axle_hir::HirType::Array {
                size: axle_hir::ArraySize::Static(_),
                ..
            }
        )
    });
    let two_index = direct_array.is_some() || static_buf_count.is_some();
    // Bounds guard for a `Checked` index into a statically-sized
    // inline array `T[N]`: emit `icmp uge idx, N → axle_panic_oob(idx, N)`
    // before the GEP. One unsigned compare covers both bounds — a
    // negative index sext'd to i64 becomes a huge unsigned value ≥ N,
    // and a too-large positive index is caught directly.
    //
    // The length is taken only from the inline-array type, never from
    // `static_buf_count`: a const-count heap buffer (`malloc<T>(N)`,
    // type `HeapOwned<T>`) has no path through `check_index_access` that
    // returns `Elided`, so guarding it here would emit a check sema can
    // never remove — an unelidable guard on a `for i { buf[i] }` loop.
    // Heap buffers (and dynamic `T[]`, a bare pointer with no runtime
    // length) get their guard from the length header instead — planned,
    // not yet emitted. `static_buf_count` still drives the typed
    // `[N x T]` GEP shape below; only the guard length is array-only.
    if matches!(check, axle_hir::BoundsCheckPolicy::Checked) {
        let static_len = match direct_array {
            Some(axle_hir::HirType::Array {
                size: axle_hir::ArraySize::Static(n),
                ..
            }) => Some(*n),
            _ => None,
        };
        if let Some(n) = static_len {
            emit_index_bounds_guard(cg, idx_val, n)?;
        }
    }
    let elem_llvm_for_key: inkwell::types::BasicTypeEnum<'ctx> = if let Some(arr_hir) = direct_array
    {
        cg.mcg.type_mapper.map(arr_hir)?
    } else if let Some(n) = static_buf_count {
        // Synthesise the `[N x elem]` LLVM type from the heap-pointer
        // element. Sema's `peel_indexable` returns the wrapped element
        // type for `HeapOwned<T>` / `HeapShared<T>` / etc.
        let elem_hir = receiver
            .ty
            .peel_indexable()
            .ok_or_else(|| internal_err(msg::index_receiver_not_indexable(&receiver.ty)))?;
        let elem_storage = cg.mcg.type_mapper.array_elem_storage_type(elem_hir)?;
        use inkwell::types::BasicType;
        elem_storage.array_type(n as u32).as_basic_type_enum()
    } else {
        let elem_hir = receiver
            .ty
            .peel_indexable()
            .ok_or_else(|| internal_err(msg::index_receiver_not_indexable(&receiver.ty)))?;
        cg.mcg.type_mapper.array_elem_storage_type(elem_hir)?
    };
    let key = crate::hir_codegen::ctx::GepCacheKey {
        base: ptr.as_value_ref() as u64,
        index: idx_val.as_value_ref() as u64,
        elem_ty: elem_llvm_for_key.as_type_ref() as u64,
        two_index,
        struct_field: false,
    };
    if let Some(cached) = cg.cached_gep(key) {
        return Ok(cached);
    }
    let gep = unsafe {
        if two_index {
            let zero = cg.const_i32_zero();
            cg.mcg.builder.build_in_bounds_gep(
                elem_llvm_for_key,
                ptr,
                &[zero, idx_val],
                gep_label,
            )?
        } else {
            cg.mcg
                .builder
                .build_in_bounds_gep(elem_llvm_for_key, ptr, &[idx_val], gep_label)?
        }
    };
    cg.record_gep(key, gep);
    Ok(gep)
}

/// Emit the Phase 2a array-bounds guard: `icmp uge idx, len → trap`.
/// `idx_i64` is the already-widened i64 index; `len` is the
/// compile-time-known element count. The unsigned `uge` catches both a
/// negative index (sext'd to a huge unsigned value) and a too-large
/// one in a single compare. On failure, `axle_panic_oob(idx, len)`
/// names the values and aborts.
fn emit_index_bounds_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    idx_i64: inkwell::values::IntValue<'ctx>,
    len: u64,
) -> Result<(), CodegenError> {
    use inkwell::IntPredicate;
    let len_v = cg.context.i64_type().const_int(len, false);
    let bad = cg.mcg.builder.build_int_compare(
        IntPredicate::UGE,
        idx_i64,
        len_v,
        labels::LL_IDX_BOUNDS_CMP,
    )?;
    crate::hir_codegen::runtime_call::emit_oob_guard(
        cg,
        bad,
        idx_i64,
        len_v,
        labels::LL_IDX_BOUNDS_PANIC,
        labels::LL_IDX_BOUNDS_OK,
        labels::LL_IDX_BOUNDS_CALL,
    )
}
