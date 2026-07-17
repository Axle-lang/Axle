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

use super::receiver;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::CastCacheKey;
use crate::hir_codegen::optimization::invariant_md;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::{expect_array_type, expect_int, ElemGep};
use axle_common::limits::ARRAY_LEN_OFFSET;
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
    // The index operand is lowered before the receiver base pointer is
    // resolved. Sema normalises index operands (a side-effectful index is
    // hoisted to its own statement), so `idx` here is side-effect-free and
    // the evaluation order relative to the receiver is not observable —
    // the two orderings are interchangeable for the values that reach here.
    let idx_raw = cg.lower_int(idx)?;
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
        // (`idx_signedness == KnownNonNeg`, stamped by
        // `hir_analyses::index_signedness`), `sext` otherwise. Both
        // produce the same 64-bit value for a non-negative i32, but
        // `zext` carries the non-negativity onward so SCEV /
        // IndVarSimplify see the canonical unsigned shape.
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
                CastCacheKey::ZEXT
            } else {
                CastCacheKey::SEXT
            },
            src_id: idx_raw.as_value_ref() as u64,
            dst_width: 64,
        };
        if let Some(cached) = cg.cached_cast(cast_key) {
            expect_int(cached, "cached widened index is an integer")?
        } else {
            let v = if idx_is_nonneg {
                cg.ir().int_z_extend(idx_raw, i64_ty, labels::LL_ZEXT)?
            } else {
                cg.ir().int_s_extend(idx_raw, i64_ty, labels::LL_SEXT)?
            };
            cg.record_cast(cast_key, v.into());
            v
        }
    };
    let ptr = receiver::receiver_base_ptr(cg, receiver, tmp_label)?;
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
    let direct_array = receiver.ty.peel_array().filter(|t| t.is_static_array());
    // Bounds guard for a `Checked` index. One unsigned `icmp uge`
    // covers both bounds — a negative index sext'd to i64 becomes a
    // huge unsigned value ≥ len, a too-large positive one is caught
    // directly — and traps through `axle_panic_oob`. The length source
    // depends on the receiver shape:
    //
    //   * Static inline array `T[N]` → the compile-time `N` from the
    //     type.
    //   * Const-count heap/dynamic buffer (`malloc<T>(N)` /
    //     `T[N](v)` with a const N, carried on `static_buf_count`) →
    //     the same compile-time `N`. LLVM's SCEV can still prove
    //     `i < N` and drop the guard in a `for i { buf[i] }` loop.
    //   * Runtime-length dynamic array `T[]` → the `length` field of
    //     the `[ capacity | length ]` header at `ptr - 8` (a
    //     `malloc<T>(n)` buffer, which always carries the header).
    //   * Any other pointer receiver with no known count (a scalar
    //     `HeapOwned<T>` indexed as a raw pointer) is **deliberately
    //     left unguarded** — its length is unknown to codegen, and sema
    //     stamps `Checked` only as a conservative default
    //     (`check_index_access`). A full dynamic guard for that shape is
    //     out of scope here; the silence is intentional, not an omission.
    //
    // The guard is emitted before the GEP-CSE lookup below, never after:
    // an `Elided` access could otherwise populate the GEP cache and a
    // later `Checked` access to the same GEP would return early and skip
    // its trap. Trap-then-lookup keeps the guard dominating every reuse.
    if matches!(check, axle_hir::BoundsCheckPolicy::Checked) {
        let const_len = direct_array
            .and_then(axle_hir::HirType::static_array_len)
            .or(static_buf_count);
        if let Some(n) = const_len {
            emit_bounds_trap(cg, idx_val, cg.context.i64_type().const_int(n, false))?;
        } else if receiver.ty.is_dynamic_array() {
            let len_v = load_dynamic_array_len(cg, ptr)?;
            emit_bounds_trap(cg, idx_val, len_v)?;
        }
    }
    // The addressing shape and the pointee type are one decision, carried in
    // a single `ElemGep` so the `[0, i]`-vs-`[i]` index count can never be
    // paired with the wrong pointee (a `[0, i]` on a scalar, or a `[i]` on an
    // array — the silent wrong-base corruption this dispatch exists to avoid).
    // `peel_indexable` returns the wrapped element type for `HeapOwned<T>` /
    // `HeapShared<T>` / etc.
    let shape: ElemGep<'ctx> = if let Some(arr_hir) = direct_array {
        // Static inline `T[N]`: address the whole `[N x T]` with `[0, i]`.
        ElemGep::Inline(expect_array_type(
            cg.mcg.type_mapper.map(arr_hir)?,
            "a static array receiver maps to an [N x T] LLVM type",
        )?)
    } else if let Some(n) = static_buf_count {
        // Heap pointer with a sema-stamped static count: synthesise the
        // `[N x elem]` type so LLVM sees the typed inline shape.
        let elem_hir = receiver
            .ty
            .peel_indexable()
            .ok_or_else(|| internal_err(msg::index_receiver_not_indexable(&receiver.ty)))?;
        let elem_storage = cg.mcg.type_mapper.array_elem_storage_type(elem_hir)?;
        use inkwell::types::BasicType;
        // `array_type` takes a `u32`; a truncating `as u32` on a count above
        // `u32::MAX` would synthesise a `[0 x elem]` (`2^32` wraps to `0`) and
        // mark every index > 0 as `inbounds` UB. Such a count is impossible
        // (sema / limits reject it first), so refuse it as a typed error
        // instead of silently under-sizing the GEP source type.
        let n_u32 =
            u32::try_from(n).map_err(|_| internal_err(msg::array_count_exceeds_llvm_limit(n)))?;
        ElemGep::Inline(elem_storage.array_type(n_u32))
    } else {
        // Flat heap `T` buffer: stride by the element type with `[i]`.
        let elem_hir = receiver
            .ty
            .peel_indexable()
            .ok_or_else(|| internal_err(msg::index_receiver_not_indexable(&receiver.ty)))?;
        ElemGep::Flat(cg.mcg.type_mapper.array_elem_storage_type(elem_hir)?)
    };
    let key = crate::hir_codegen::ctx::GepCacheKey {
        base: ptr.as_value_ref() as u64,
        index: idx_val.as_value_ref() as u64,
        elem_ty: shape.pointee().as_type_ref() as u64,
        two_index: shape.is_inline(),
        struct_field: false,
    };
    if let Some(cached) = cg.cached_gep(key) {
        return Ok(cached);
    }
    // SAFETY: a `Checked` index has already been trapped by `emit_bounds_trap`
    // above if out of range, and an `Elided` / unchecked index carries
    // sema-proven static bounds (`static_array_len` / `static_buf_count`) — so
    // `idx_val` is within the allocation and `element_gep`'s inbounds
    // precondition holds. inkwell's GEP builders are `unsafe` only as an API
    // boundary: they emit a non-dereferencing address computation.
    let gep = unsafe { cg.ir().element_gep(shape, ptr, idx_val, gep_label)? };
    cg.record_gep(key, gep);
    Ok(gep)
}

/// Load the runtime `length` of a dynamic array `T[]` from its
/// `[ capacity | length ]` header (`base_ptr + ARRAY_LEN_OFFSET`). The
/// load carries `!invariant.load`: a `malloc<T>(n)` buffer never
/// resizes, so LLVM may hoist the length fetch out of an indexing loop
/// and CSE it across accesses.
fn load_dynamic_array_len<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    base_ptr: PointerValue<'ctx>,
) -> Result<inkwell::values::IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let len_gep = crate::hir_codegen::mem::header_slot(
        cg,
        base_ptr,
        ARRAY_LEN_OFFSET,
        labels::LL_IDX_LEN_GEP,
    )?;
    let len_loaded = cg.ir().load(i64_ty, len_gep, labels::LL_IDX_LEN_LOAD)?;
    invariant_md::attach_to_load_value(cg.context, len_loaded)?;
    Ok(expect_int(
        len_loaded,
        "dynamic array length loads as an i64",
    )?)
}

/// Lower `arr.length` ([`axle_hir::HirExprKind::ArrayLen`]) to an `i64`
/// element count. A static array `T[N]` yields the compile-time constant
/// `N`; a dynamic array / heap buffer loads its `[cap | length]` header.
pub(in crate::hir_codegen) fn array_len<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
) -> Result<inkwell::values::BasicValueEnum<'ctx>, CodegenError> {
    if let Some(n) = receiver.ty.static_array_len() {
        return Ok(cg.context.i64_type().const_int(n, false).into());
    }
    let base_ptr = receiver::receiver_base_ptr(cg, receiver, labels::LL_IDX_LEN_GEP)?;
    let len = load_dynamic_array_len(cg, base_ptr)?;
    Ok(len.into())
}

/// Emit the array-bounds trap shared by every `arr[i]` guard:
/// `icmp uge idx, len → axle_panic_oob(idx, len)`. One unsigned
/// compare covers both bounds — a negative index sext'd to i64 becomes
/// a huge unsigned value ≥ len, a too-large positive one is caught
/// directly — and aborts naming the offending values. `len_v` is the
/// element count: the compile-time `N` for a static / const-count
/// array, the header `length` ([`load_dynamic_array_len`]) for a
/// runtime-length dynamic one.
fn emit_bounds_trap<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    idx_i64: inkwell::values::IntValue<'ctx>,
    len_v: inkwell::values::IntValue<'ctx>,
) -> Result<(), CodegenError> {
    use inkwell::IntPredicate;
    let bad = cg
        .ir()
        .int_compare(IntPredicate::UGE, idx_i64, len_v, labels::LL_IDX_BOUNDS_CMP)?;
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
