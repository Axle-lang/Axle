//! `arr[i]` lowering — read path + shared GEP computation reused
//! by `assignment::index_lvalue_ptr` so the write side can't drift.
//!
//! The interesting bits:
//!
//! * [`compute_index_gep`] dispatches on receiver type — `Array<T, N>`
//!   takes the `[0, i]` two-index GEP shape, every other pointer
//!   wrapper takes a flat `[i]` GEP on the element type.
//! * [`receiver_base_ptr`] resolves the GEP base pointer; for
//!   `Local` / `Param` receivers of heap-pointer type it routes
//!   through [`cached_heap_pointer_payload`] so the per-block
//!   `heap_ptr_cache` collapses repeated indexes into the same
//!   array within a block.
//! * [`HirType::peel_array`] / [`HirType::peel_indexable`] are the
//!   canonical type peelers the dispatch uses to pick the right
//!   GEP shape; [`HirType::is_pointer_like`] gates the cached-load
//!   shortcut in [`cached_heap_pointer_payload`].

use super::super::{slot, HeapPtrSlot, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::labels;
use axle_hir::{HirExpr, HirType};
use inkwell::values::{BasicValueEnum, PointerValue};

/// `arr[i]` — pick the GEP shape from `receiver.ty`.
///
/// Thin wrapper over [`compute_index_gep`] that loads the element.
/// Read and write paths share the same dispatcher.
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
    let gep = compute_index_gep(
        cg,
        receiver,
        idx,
        idx_signedness,
        check,
        labels::LL_ARR_TMP,
        labels::LL_INDEX_GEP,
    )?;
    if let Some(forwarded) = cg.cached_gep_value(gep) {
        return super::super::array_storage::narrow_to_hir(cg, forwarded, result_ty);
    }
    let storage_ty = cg.mcg.type_mapper.array_elem_storage_type(result_ty)?;
    let raw = cg.typed_load(storage_ty, gep, result_ty, labels::LL_IDX_LOAD)?;
    // Attach the `!range` implied by the HIR element type (Bool → i8
    // [0,2) ; Char → i32 [0,0x110000)). The dispatcher is the single
    // source of bounds — bool/char no longer hand-wired here.
    super::super::optimization::range_md::attach_for_hir_load(cg.context, raw, result_ty);
    // Seed the forwarding cache so a second read of the same SSA
    // GEP in the same block hits without going through the load.
    // Use the load-side seeder which doesn't invalidate the entries
    // for unrelated GEPs — reads don't change memory.
    cg.seed_gep_value_from_load(gep, raw);
    super::super::array_storage::narrow_to_hir(cg, raw, result_ty)
}

/// Shared GEP computation for `arr[i]` — used by both the read
/// path ([`index`]) and the write path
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
    let ptr = receiver_base_ptr(cg, receiver, tmp_label)?;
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
    let key = super::super::ctx::GepCacheKey {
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
    super::super::runtime_call::emit_oob_guard(
        cg,
        bad,
        idx_i64,
        len_v,
        labels::LL_IDX_BOUNDS_PANIC,
        labels::LL_IDX_BOUNDS_OK,
        labels::LL_IDX_BOUNDS_CALL,
    )
}

/// Build (or reuse) the struct-field GEP for `(recv_ptr, struct_ty, index)`.
/// Routes through the per-block GEP CSE cache so repeated
/// `obj.field` reads — and matched read+write pairs like
/// `obj.x = obj.x + 1` — collapse to a single `getelementptr`.
///
/// The cache key is `(recv_ptr SSA identity, field index, struct
/// LLVM type)`; the cosmetic IR label is contributed by the caller
/// since read sites use `field.gep` and the lvalue write sites use
/// `lv.field`. Cache hits ignore the label entirely (LLVM doesn't
/// preserve it across SSA reuse anyway).
pub(in crate::hir_codegen) fn cached_struct_field_gep<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    struct_ty: inkwell::types::StructType<'ctx>,
    recv_ptr: PointerValue<'ctx>,
    index: u32,
    label: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    use inkwell::types::AsTypeRef;
    use inkwell::values::AsValueRef;
    let key = super::super::ctx::GepCacheKey {
        base: recv_ptr.as_value_ref() as u64,
        index: index as u64,
        elem_ty: struct_ty.as_type_ref() as u64,
        two_index: false,
        struct_field: true,
    };
    if let Some(cached) = cg.cached_gep(key) {
        return Ok(cached);
    }
    // Field 0 lives at offset 0 by definition (no struct prologue in
    // LLVM), so `getelementptr %S, ptr %p, i32 0, i32 0` is exactly
    // `%p`. Skipping the GEP keeps the IR slim and lets later passes
    // CSE field-0 reads against the receiver directly. Cache the
    // identity mapping so repeated calls stay O(1).
    if index == 0 {
        cg.record_gep(key, recv_ptr);
        return Ok(recv_ptr);
    }
    let gep = cg
        .mcg
        .builder
        .build_struct_gep(struct_ty, recv_ptr, index, label)?;
    cg.record_gep(key, gep);
    Ok(gep)
}

/// Obtain the LLVM pointer that addresses `receiver`'s backing
/// storage. For `HirExprKind::Local` / `Param` we read the alloca
/// directly from `cg.state.bindings.locals` / `cg.state.bindings.params` so writes through an
/// `arr[i] = ...` land on the original slot instead of a fresh
/// rvalue spill (which would silently discard the write).
///
/// For every other receiver shape we fall back to `lower_expr` +
/// pointer-or-spill, which is correct for reads and best-effort
/// for writes.
pub(in crate::hir_codegen) fn receiver_base_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    tmp_label: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    use axle_hir::HirExprKind;
    match &receiver.kind {
        // Local of a heap-pointer type stores **the pointer** in its
        // alloca, not the buffer. GEPing into the alloca directly would
        // index into the stack-resident pointer slot. Load the pointer
        // first so the subsequent GEP walks the heap buffer instead.
        // A `LocalSlot::Direct` of pointer type already IS the buffer
        // pointer — no load to elide.
        HirExprKind::Local(id) => {
            let s = cg.resolve_local(*id, ctx_hint::INDEX_RECEIVER)?;
            match s {
                slot::LocalSlot::Alloca(alloca) => {
                    cached_heap_pointer_payload(cg, &receiver.ty, alloca, HeapPtrSlot::Local(id.0))
                }
                slot::LocalSlot::Direct(v) => Ok(v.into_pointer_value()),
            }
        }
        HirExprKind::Param(id) => {
            let s = cg.resolve_param(*id, ctx_hint::INDEX_RECEIVER)?;
            match s {
                slot::ParamSlot::Alloca(alloca) => {
                    // Static inline arrays cross the ABI as opaque
                    // pointers (see `HirTypeMapper::param_abi_type`),
                    // so a mutated `T[N]` param's alloca holds the
                    // pointer to the caller's buffer — load it before
                    // GEPing, same shape as the pointer-like wrappers.
                    let is_static_array = matches!(
                        &receiver.ty,
                        axle_hir::HirType::Array {
                            size: axle_hir::ArraySize::Static(_),
                            ..
                        }
                    );
                    if is_static_array {
                        if let Some(cached) = cg.cached_heap_ptr(HeapPtrSlot::Param(id.0)) {
                            return Ok(cached);
                        }
                        let ptr_ty = cg.opaque_ptr_type();
                        let loaded = cg
                            .mcg
                            .builder
                            .build_load(ptr_ty, alloca, labels::LL_HEAP_PTR_LOAD)?
                            .into_pointer_value();
                        cg.record_heap_ptr(HeapPtrSlot::Param(id.0), loaded);
                        return Ok(loaded);
                    }
                    cached_heap_pointer_payload(cg, &receiver.ty, alloca, HeapPtrSlot::Param(id.0))
                }
                slot::ParamSlot::Direct(v) => Ok(v.into_pointer_value()),
            }
        }
        _ => {
            let recv_val = cg.lower_expr(receiver)?;
            match recv_val {
                BasicValueEnum::PointerValue(p) => Ok(p),
                BasicValueEnum::ArrayValue(_) => {
                    cg.entry_alloca_init(recv_val.get_type(), recv_val, tmp_label)
                }
                _ => Err(internal_err(msg::index_receiver_not_indexable(
                    &receiver.ty,
                ))),
            }
        }
    }
}

/// Resolve the heap-buffer pointer that the index path will GEP
/// into, with a per-block cache for `Local` / `Param` receivers.
///
/// For heap-pointer wrappers (`HeapOwned<T>`, `HeapShared<T>`,
/// `Borrow<T>`, `ArenaRef<T>`) the alloca at `slot` holds the
/// pointer to the heap buffer, not the buffer itself — GEPing into
/// the alloca directly would index into the stack-resident pointer
/// slot. This function emits the `load ptr, ptr %slot` once per
/// basic block (no aliased stores can reach the alloca without
/// going through `addr_of` or a call, both of which trip
/// [`ProgramCodegen::clear_local_load_cache`]), so subsequent reads
/// of `arr[i]`, `arr[j]`, … reuse a single SSA pointer.
///
/// Inline arrays and scalar receivers short-circuit at the type
/// check below: there's no load to elide, so they keep the alloca
/// pointer unchanged and skip the cache machinery entirely.
fn cached_heap_pointer_payload<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver_ty: &HirType,
    slot_ptr: PointerValue<'ctx>,
    cache_key: HeapPtrSlot,
) -> Result<PointerValue<'ctx>, CodegenError> {
    // Dynamic-sized arrays (`T[]`) lower to an opaque pointer at the
    // LLVM level — the local / param alloca holds the heap-buffer
    // address, not the inline buffer. Treat them the same as the
    // pointer-like wrappers: load the slot once, GEP through the
    // loaded buffer. Without this, `local[i]` GEPs into the alloca's
    // pointer-storage slot instead of the heap buffer, corrupting
    // memory the moment a write hits an "index ≥ 1" cell.
    let is_dynamic_array = matches!(
        receiver_ty,
        HirType::Array {
            size: axle_hir::ArraySize::Dynamic,
            ..
        }
    );
    if !receiver_ty.is_pointer_like() && !is_dynamic_array {
        // Inline arrays / scalars: no load to elide, no cache entry
        // to maintain. Skip the cache machinery.
        return Ok(slot_ptr);
    }
    if let Some(cached) = cg.cached_heap_ptr(cache_key) {
        return Ok(cached);
    }
    let ptr_ty = cg.opaque_ptr_type();
    let loaded = cg
        .mcg
        .builder
        .build_load(ptr_ty, slot_ptr, labels::LL_HEAP_PTR_LOAD)?
        .into_pointer_value();
    cg.record_heap_ptr(cache_key, loaded);
    Ok(loaded)
}
