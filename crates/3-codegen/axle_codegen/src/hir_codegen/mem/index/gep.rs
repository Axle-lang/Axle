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

pub(super) use super::plan::{Addressing, GepPlan};
use super::receiver;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::CastCacheKey;
use crate::hir_codegen::optimization::invariant_md;
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::{
    expect_array_type, expect_int, Addr, ElemGep, InBounds, IndexAbort, IndexGuardLabels,
};
use axle_common::limits::ARRAY_LEN_OFFSET;
use axle_hir::HirExpr;
use inkwell::values::PointerValue;

/// One indexed access and every fact sema stamped on it.
///
/// The three stamps travel together through the read path, the write path and
/// the vector builtins, and two of them are same-typed enums whose swap would
/// be silent, so they are grouped rather than threaded positionally
/// (CONV-013/014).
#[derive(Clone, Copy)]
pub(in crate::hir_codegen) struct IndexAccess<'a> {
    /// The array place being indexed.
    pub receiver: &'a HirExpr,
    /// The index operand.
    pub idx: &'a HirExpr,
    /// `zext` vs `sext` for the i32 → i64 widening.
    pub idx_signedness: axle_hir::IndexSignedness,
    /// Whether a bounds guard is emitted at all.
    pub check: axle_hir::BoundsCheckPolicy,
    /// Where this receiver's element count lives — the one field that decides
    /// both the length the guard compares against and the GEP source type the
    /// access is addressed through, so the two cannot name different buffers.
    pub len_source: axle_hir::HirLenSource,
}

impl<'a> IndexAccess<'a> {
    /// An access with no guard — a vector builtin's multi-lane `load` / `store`,
    /// where a single-element bounds check would be the wrong question and the
    /// intrinsic is unchecked by contract.
    ///
    /// A vector builtin addresses its buffer through a call argument, not an
    /// [`axle_hir::HirIndexExpr`], so there is no per-access `len_source` stamp
    /// to read. The one still-authoritative source is the declaring local's
    /// [`axle_hir::HirLocal::static_buf_count`] — the same sema stamp
    /// `hir_analyses::len_source` folds into an ordinary access's field, and one
    /// `hir_analyses::buf_count` has already cleared for every local the body
    /// re-binds, so a surviving count names a single-assignment buffer. Resolving
    /// it here keeps [`compute_index_gep`] reading exactly one field for both the
    /// guard and the GEP shape; `check` is [`axle_hir::BoundsCheckPolicy::Elided`]
    /// by the builtin's contract, so no guard can disagree with it.
    pub fn unchecked(cg: &ProgramCodegen<'_, '_>, receiver: &'a HirExpr, idx: &'a HirExpr) -> Self {
        let len_source = match &receiver.kind {
            axle_hir::HirExprKind::Local(id) => cg
                .current_local(*id)
                .and_then(|l| l.static_buf_count)
                .map_or(axle_hir::HirLenSource::Unknown, |n| {
                    axle_hir::HirLenSource::Const(n)
                }),
            _ => axle_hir::HirLenSource::Unknown,
        };
        IndexAccess {
            receiver,
            idx,
            idx_signedness: axle_hir::IndexSignedness::default(),
            check: axle_hir::BoundsCheckPolicy::Elided,
            len_source,
        }
    }

    /// An unguarded access whose length sema **did** stamp — the gather
    /// prefetch's, which reads the stamp to weigh the table against the host's
    /// cache and hands the same field here so the GEP shape is picked from it
    /// too.
    ///
    /// Separate from [`Self::unchecked`] rather than a parameter on it: the
    /// vector builtins that call that one address an intrinsic's raw buffer,
    /// which carries no stamp at all, and resolving a count from the declaring
    /// local is the best answer available *there*. Here a stamp exists, and
    /// re-deriving a second opinion beside it is the drift channel
    /// [`compute_index_gep`] spends a paragraph refusing to open.
    pub fn hinted(
        receiver: &'a HirExpr,
        idx: &'a HirExpr,
        len_source: axle_hir::HirLenSource,
    ) -> Self {
        IndexAccess {
            receiver,
            idx,
            idx_signedness: axle_hir::IndexSignedness::default(),
            check: axle_hir::BoundsCheckPolicy::Elided,
            len_source,
        }
    }
}

/// Shared GEP computation for `arr[i]` — used by both the read path
/// ([`super::read::index`]) and the write path
/// ([`crate::hir_codegen::assignment::lvalue_ptr`] for `HirLValue::Index`), so
/// the write path can't diverge and emit a mismatched `[0, i]` GEP on a
/// pointer-to-scalar.
///
/// Two shapes, picked from the receiver type and the stamped
/// [`IndexAccess::len_source`]:
///
/// * Receiver peels to a static `Array<T, N>`, or its length source is a
///   constant `N` → GEP `[0, i]` on source type `[N x T]`.
/// * Any other pointer wrapper (`HeapOwned<T>`, `HeapShared<T>`, `Borrow<T>`,
///   `Nullable<T>`, `ArenaRef<T>`) → GEP `[i]` on source type `T`.
pub(in crate::hir_codegen) fn compute_index_gep<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    access: IndexAccess<'_>,
    plan: GepPlan<'_>,
) -> Result<Addr<'ctx>, CodegenError> {
    let IndexAccess {
        receiver,
        idx,
        idx_signedness,
        check,
        len_source,
    } = access;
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
    // The addressing mode is the caller's, not the receiver's: the same
    // `self.slots` is a copy to read from and a place to write to.
    let ptr = match plan.addressing {
        Addressing::Value => receiver::receiver_base_ptr(cg, receiver, plan.tmp_label)?,
        // A hint addresses the receiver's own storage for the same reason a
        // write does: a copy would name a buffer the program never reads from.
        Addressing::Place | Addressing::Hint => {
            receiver::place_base_ptr(cg, receiver, plan.tmp_label)?
        }
    };
    // Per-block GEP CSE — `arr[col] = arr[col] + arr[col-1]; if
    // arr[col] > …` would otherwise emit three identical
    // `getelementptr inbounds i32, ptr %buf, i32 %col`. Reuse the
    // first one across the same block when the operands match by
    // SSA identity. The cache key uses raw value-ref / type-ref
    // pointers; keeping any of those alive is the IR builder's
    // responsibility.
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
    //     left unguarded** — nothing in the program says how many
    //     elements it has, so there is no length to compare against.
    //     Sema stamps `Checked` only as a conservative default
    //     (`check_index_access`) and pairs it with `HirLenSource::Unknown`,
    //     which is what says "no length exists here". A full dynamic guard
    //     for that shape is out of scope here; the silence is intentional,
    //     not an omission.
    //
    // The guard is emitted before the GEP-CSE lookup below, never after:
    // an `Elided` access could otherwise populate the GEP cache and a
    // later `Checked` access to the same GEP would return early and skip
    // its trap. Trap-then-lookup keeps the guard dominating every reuse.
    // The evidence the `inbounds` claim rests on, produced before it is made.
    // Every path names what it rests on, so an unbacked claim is one grep and
    // carries its reason where it is written.
    let proof = match (check, len_source) {
        (axle_hir::BoundsCheckPolicy::Checked, axle_hir::HirLenSource::Const(n)) => {
            emit_bounds_trap(cg, idx_val, cg.context.i64_type().const_int(n, false))?
        }
        (axle_hir::BoundsCheckPolicy::Checked, axle_hir::HirLenSource::Header) => {
            let len_v = load_dynamic_array_len(cg, ptr)?;
            emit_bounds_trap(cg, idx_val, len_v)?
        }
        // No length exists for this receiver — see the "deliberately left
        // unguarded" case above. A header load here would compare the index
        // against whatever precedes the buffer, so nothing is emitted, and the
        // claim below is the one thing here that is not backed.
        (axle_hir::BoundsCheckPolicy::Checked, axle_hir::HirLenSource::Unknown) => {
            InBounds::assume_static("no length exists for this receiver; unbacked")
        }
        // Sema elided the guard on a bound it proved — a static array's length
        // or a stamped element count.
        (axle_hir::BoundsCheckPolicy::Elided, _) => {
            InBounds::assume_static("sema proved the bound and elided the guard")
        }
    };
    // The addressing shape and the pointee type are one decision, carried in
    // a single `ElemGep` so the `[0, i]`-vs-`[i]` index count can never be
    // paired with the wrong pointee (a `[0, i]` on a scalar, or a `[i]` on an
    // array — the silent wrong-base corruption this dispatch exists to avoid).
    // `peel_indexable` returns the wrapped element type for `HeapOwned<T>` /
    // `HeapShared<T>` / etc.
    //
    // The shape is picked from the SAME `len_source` the guard above reads, not
    // from a second lookup of the count on `HirLocal`: a `Header` guard paired
    // with an `[N x elem]` `inbounds` GEP is undefined behaviour rather than a
    // trap, and two predicates that merely happen to agree are a drift channel
    // (CONV-001). One field, one decision.
    let shape: ElemGep<'ctx> = if let Some(arr_hir) = direct_array {
        // Static inline `T[N]`: address the whole `[N x T]` with `[0, i]`.
        ElemGep::Inline(expect_array_type(
            cg.mcg.type_mapper.map(arr_hir)?,
            "a static array receiver maps to an [N x T] LLVM type",
        )?)
    } else if let axle_hir::HirLenSource::Const(n) = len_source {
        // Heap-backed buffer whose element count sema resolved to a constant
        // (`hir_analyses::len_source` folds in the declaring local's
        // `static_buf_count` for `T[N]` / `T[N](v)` / `malloc<T>(N)`):
        // synthesise the `[N x elem]` type so LLVM sees the typed inline shape.
        // Without it, SCEV / IndVarSimplify keep the loop induction at
        // `i32 + sext` instead of widening to `i64`, which trips the
        // LoopVectorize cost model into vectorising strided-store loops as
        // N-way scatter — slower than scalar on x86-64 even with AVX-512.
        // clang and rustc both reach the typed shape natively.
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
        // A hint's GEP carries no `inbounds`, so the two are different values
        // for the same base and index. Sharing one would hand a hint the
        // stronger claim it deliberately does not make.
        hint: matches!(plan.addressing, Addressing::Hint),
    };
    if let Some(cached) = cg.cached_gep(key) {
        return Ok(Addr::assume(cached, shape.element_type()));
    }
    let gep = match plan.addressing {
        // A hint makes no in-bounds claim at all — see `Addressing::Hint` — so
        // it takes the address that carries none, and the proof above is not
        // consulted.
        Addressing::Hint => cg
            .ir()
            .element_gep_unchecked(shape, ptr, idx_val, plan.gep_label)?,
        Addressing::Value | Addressing::Place => cg
            .ir()
            .element_addr(shape, ptr, idx_val, proof, plan.gep_label)?
            .ptr(),
    };
    cg.record_gep(key, gep);
    // The element type the address holds is `shape`'s own — the same value the
    // GEP was computed through, so a load or a store at this address cannot ask
    // for a width the addressing did not use.
    Ok(Addr::assume(gep, shape.element_type()))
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
    let len_gep = crate::hir_codegen::mem::header_slot(
        cg,
        base_ptr,
        axle_common::limits::ARRAY_HEADER_SIZE,
        ARRAY_LEN_OFFSET,
        labels::LL_IDX_LEN_GEP,
    )?;
    let len_loaded = cg.ir().load_at(len_gep, labels::LL_IDX_LEN_LOAD)?;
    invariant_md::attach_to_load_value(cg.context, len_loaded)?;
    Ok(expect_int(
        len_loaded,
        "dynamic array length loads as an i64",
    )?)
}

/// Lower `arr.length` ([`axle_hir::HirExprKind::ArrayLen`]) to an `i64` element
/// count, from the source sema stamped on the node.
///
/// A length that is not stamped is loaded from the `[capacity | length]`
/// header — the shape every heap buffer carries, and what an unstamped node
/// (a pre-field `stdlib_meta.bin` blob) would have produced before the stamp
/// existed. The fallback is here and not in the *guard* path because reading a
/// length is not the same risk as trusting one: `arr.length` on a receiver with
/// no header is already a malformed program, where a bounds guard reading the
/// wrong length silently admits an out-of-bounds access.
pub(in crate::hir_codegen) fn array_len<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    len: &axle_hir::HirArrayLen,
) -> Result<inkwell::values::BasicValueEnum<'ctx>, CodegenError> {
    if let axle_hir::HirLenSource::Const(n) = len.len_source {
        return Ok(cg.context.i64_type().const_int(n, false).into());
    }
    let base_ptr = receiver::receiver_base_ptr(cg, &len.receiver, labels::LL_IDX_LEN_GEP)?;
    let loaded = load_dynamic_array_len(cg, base_ptr)?;
    Ok(loaded.into())
}

/// The element count of a receiver whose length source sema stamped — the
/// hoisted-precheck counterpart of the per-access guard above, reading the same
/// field so the two cannot pick different lengths for the same buffer.
///
/// [`HirLenSource::Unknown`] is a typed internal error rather than a fallback:
/// `loop_bounds_hoist` only ever hoists an access whose length it could read,
/// so reaching here unstamped means the stamp and the hoist gate have drifted.
/// Guessing a header load there is the failure mode this signature exists to
/// make impossible — it reads whatever precedes the buffer.
pub(in crate::hir_codegen) fn stamped_array_len<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    len_source: axle_hir::HirLenSource,
) -> Result<inkwell::values::IntValue<'ctx>, CodegenError> {
    match len_source {
        axle_hir::HirLenSource::Const(n) => Ok(cg.context.i64_type().const_int(n, false)),
        axle_hir::HirLenSource::Header => {
            let base_ptr = receiver::receiver_base_ptr(cg, receiver, labels::LL_IDX_LEN_GEP)?;
            load_dynamic_array_len(cg, base_ptr)
        }
        axle_hir::HirLenSource::Unknown => {
            Err(internal_err(msg::HOISTED_PRECHECK_LENGTH_UNSTAMPED))
        }
    }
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
) -> Result<InBounds, CodegenError> {
    let panic_ty = cg.context.void_type().fn_type(
        &[cg.context.i64_type().into(), cg.context.i64_type().into()],
        false,
    );
    let panic_fn = cg.declare_runtime_fn(axle_common::abi::symbol::PANIC_OOB, panic_ty)?;
    let (proof, br) = cg.ir().guard_index(
        idx_i64,
        len_v,
        IndexGuardLabels {
            compare: labels::LL_IDX_BOUNDS_CMP,
            abort_block: labels::LL_IDX_BOUNDS_PANIC,
            ok_block: labels::LL_IDX_BOUNDS_OK,
            abort_call: labels::LL_IDX_BOUNDS_CALL,
        },
        IndexAbort {
            panic_fn,
            args: &[idx_i64.into(), len_v.into()],
        },
    )?;
    // The abort path is cold — which is a judgement about this program, not
    // about the geometry, so the kernel hands the branch back rather than
    // deciding it.
    if let Some(br) = br {
        branch_weights::attach(cg.context, br, BranchProfile::RuntimeErrorGuard)?;
    }
    Ok(proof)
}
