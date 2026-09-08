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

use super::length::{emit_bounds_trap, load_dynamic_array_len};
pub(super) use super::plan::{Addressing, GepPlan};
use super::receiver;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::CastCacheKey;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::{
    array_type_of, expect_array_type, expect_int, Addr, ElemGep, InBounds, IndexProof,
};
use axle_hir::HirExpr;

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

    let idx_val = widen_index(cg, idx, idx_signedness)?;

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

    // Emitted before the GEP-CSE lookup, never after: an `Elided` access would
    // otherwise populate the cache and a later `Checked` access to the same GEP
    // would return early and skip its trap.
    let proof = discharge_bounds(cg, idx_val, ptr, check, len_source)?;
    let shape = gep_shape(cg, receiver, len_source)?;

    emit_or_reuse_gep(cg, ptr, idx_val, shape, proof, plan)
}

/// The index operand, widened to i64 — the canonical pointer-arithmetic width
/// on x86-64.
///
/// Without the widening LLVM emits the GEP at the source-typed i32 width and
/// IndVarSimplify keeps the loop induction narrow and `sext`ed, blocking
/// SCEV-driven loop optimisations and tipping the vectoriser cost model the
/// wrong way. clang and rustc always emit i64 GEP indices.
///
/// Lowered before the receiver's base pointer is resolved. Sema normalises
/// index operands — a side-effectful index is hoisted to its own statement —
/// so `idx` is side-effect-free here and the two evaluation orders are
/// interchangeable for the values that reach this point.
fn widen_index<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    idx: &HirExpr,
    idx_signedness: axle_hir::IndexSignedness,
) -> Result<inkwell::values::IntValue<'ctx>, CodegenError> {
    use inkwell::values::AsValueRef;

    let idx_raw = cg.lower_int(idx)?;
    let i64_ty = cg.context.i64_type();
    if idx_raw.get_type() == i64_ty {
        return Ok(idx_raw);
    }

    // `zext` when the index is provably non-negative, `sext` otherwise. Both
    // produce the same 64-bit value for a non-negative i32, but `zext` carries
    // the non-negativity onward so SCEV / IndVarSimplify see the canonical
    // unsigned shape. The signedness is the sema-stamped
    // `HirIndexExpr.idx_signedness`; codegen reads the field rather than
    // matching on the HIR shape (CONV-001).
    let idx_is_nonneg = matches!(idx_signedness, axle_hir::IndexSignedness::KnownNonNeg);

    // Per-block CSE on the cast itself, keyed on the chosen opcode and the
    // source SSA id, so `arr[i] + brr[i]` reuses one extension across both.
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
        return Ok(expect_int(cached, "cached widened index is an integer")?);
    }

    let v = if idx_is_nonneg {
        cg.ir().int_z_extend(idx_raw, i64_ty, labels::LL_ZEXT)?
    } else {
        cg.ir().int_s_extend(idx_raw, i64_ty, labels::LL_SEXT)?
    };
    cg.record_cast(cast_key, v.into());
    Ok(v)
}

/// The in-bounds claim this access is entitled to make, and the guard that
/// earns it.
///
/// One unsigned `icmp uge` covers both bounds: a negative index sext'd to i64
/// becomes a huge unsigned value ≥ len, and a too-large positive one is caught
/// directly. Each arm names the length it compares against. The proof is a
/// value, so there is no spelling downstream that reaches `inbounds` without
/// one.
fn discharge_bounds<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    idx_val: inkwell::values::IntValue<'ctx>,
    ptr: inkwell::values::PointerValue<'ctx>,
    check: axle_hir::BoundsCheckPolicy,
    len_source: axle_hir::HirLenSource,
) -> Result<IndexProof<'ctx>, CodegenError> {
    Ok(match (check, len_source) {
        // A compile-time count, from the type or from the declaring local's
        // `static_buf_count`. Comparing against the constant rather than a
        // loaded header is what lets LLVM's SCEV prove `i < N` and drop the
        // guard entirely in a `for i { buf[i] }` loop.
        (axle_hir::BoundsCheckPolicy::Checked, axle_hir::HirLenSource::Const(n)) => {
            let len = cg.ir().const_exact(cg.context.i64_type(), i128::from(n))?;
            IndexProof::Bounded(emit_bounds_trap(cg, idx_val, len)?)
        }
        (axle_hir::BoundsCheckPolicy::Checked, axle_hir::HirLenSource::Header) => {
            let len_v = load_dynamic_array_len(cg, ptr)?;
            IndexProof::Bounded(emit_bounds_trap(cg, idx_val, len_v)?)
        }
        // No length exists for this receiver — a scalar `HeapOwned<T>` or a raw
        // `ptr<T>` addressed as a buffer. A header load would compare the index
        // against whatever precedes the allocation, so no guard is emitted; and
        // because nothing bounds the index, no claim is made either. `inbounds`
        // on an index that can leave the allocation lets the optimiser fold
        // against a range nobody established, including deleting a bounds check
        // further down — a clean trap becomes a wrong read.
        (axle_hir::BoundsCheckPolicy::Checked, axle_hir::HirLenSource::Unknown) => {
            IndexProof::Unbounded {
                because: "no length exists for this receiver",
            }
        }
        // Sema proved the bound and elided the guard — a static array's length
        // or a stamped element count. The claim is the compiler's own.
        (axle_hir::BoundsCheckPolicy::Elided, _) => IndexProof::Bounded(InBounds::assume_static(
            idx_val,
            "sema proved the bound and elided the guard",
        )),
        // The author signed for the bound under `unsafe`. The claim rests on
        // that signature, not on anything the compiler proved — and it is a
        // claim the language already lets them make, so it is honoured and
        // named for what it is.
        (axle_hir::BoundsCheckPolicy::Waived, _) => IndexProof::Bounded(InBounds::assume_static(
            idx_val,
            "`unsafe` waived the guard; the author signed",
        )),
    })
}

/// The addressing shape and the pointee type, as one decision.
///
/// Carried in a single [`ElemGep`] so the `[0, i]`-vs-`[i]` index count can
/// never be paired with the wrong pointee — a `[0, i]` on a scalar, or a `[i]`
/// on an array, is the silent wrong-base corruption this dispatch exists to
/// avoid.
///
/// The shape is picked from the SAME `len_source` [`discharge_bounds`] reads,
/// not from a second lookup of the count on `HirLocal`: a `Header` guard paired
/// with an `[N x elem]` `inbounds` GEP is undefined behaviour rather than a
/// trap, and two predicates that merely happen to agree are a drift channel
/// (CONV-001). One field, one decision.
fn gep_shape<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &axle_hir::HirExpr,
    len_source: axle_hir::HirLenSource,
) -> Result<ElemGep<'ctx>, CodegenError> {
    // `peel_array` returns `Some` for both static `T[N]` and dynamic `T[]`
    // shapes. Only STATIC arrays sit inline in their parent storage; a dynamic
    // array lowers to an opaque pointer (the heap buffer's address), and
    // emitting `[0 x T] [0, i]` on it would walk a zero-sized array and
    // silently corrupt whatever is stored after the pointer slot.
    if let Some(arr_hir) = receiver.ty.peel_array().filter(|t| t.is_static_array()) {
        return Ok(ElemGep::Inline(expect_array_type(
            cg.mcg.type_mapper.map(arr_hir)?,
            "a static array receiver maps to an [N x T] LLVM type",
        )?));
    }

    // `peel_indexable` returns the wrapped element type for `HeapOwned<T>` /
    // `HeapShared<T>` / etc.
    let elem_hir = receiver
        .ty
        .peel_indexable()
        .ok_or_else(|| internal_err(msg::index_receiver_not_indexable(&receiver.ty)))?;
    let elem_storage = cg.mcg.type_mapper.array_elem_storage_type(elem_hir)?;

    let axle_hir::HirLenSource::Const(n) = len_source else {
        // Flat heap `T` buffer: stride by the element type with `[i]`.
        return Ok(ElemGep::Flat(elem_storage));
    };

    // Heap-backed buffer whose element count sema resolved to a constant
    // (`hir_analyses::len_source` folds in the declaring local's
    // `static_buf_count` for `T[N]` / `T[N](v)` / `malloc<T>(N)`): synthesise
    // the `[N x elem]` type so LLVM sees the typed inline shape. Without it,
    // SCEV / IndVarSimplify keep the loop induction at `i32 + sext` instead of
    // widening to `i64`, which trips the LoopVectorize cost model into
    // vectorising strided-store loops as N-way scatter — slower than scalar on
    // x86-64 even with AVX-512. clang and rustc both reach the typed shape.
    //
    // `array_type_of` refuses a count LLVM cannot carry rather than truncating:
    // a shorter synthesised array would mark every index past its end as
    // `inbounds` UB. Sema and `limits` reject such a count first, so the door's
    // refusal is unreachable — and it is the door rather than a local
    // `try_from` so a count is converted in one place across codegen.
    Ok(ElemGep::Inline(array_type_of(elem_storage, n)?))
}

/// The GEP itself, reusing the block's if one with the same operands is
/// already there.
///
/// The cache key uses raw value-ref / type-ref pointers; keeping any of those
/// alive is the IR builder's responsibility. Without the reuse,
/// `arr[col] = arr[col] + arr[col - 1]` emits three identical
/// `getelementptr inbounds i32, ptr %buf, i32 %col`.
fn emit_or_reuse_gep<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: inkwell::values::PointerValue<'ctx>,
    idx_val: inkwell::values::IntValue<'ctx>,
    shape: ElemGep<'ctx>,
    proof: IndexProof<'ctx>,
    plan: GepPlan<'_>,
) -> Result<Addr<'ctx>, CodegenError> {
    use inkwell::types::AsTypeRef;
    use inkwell::values::AsValueRef;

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
        // it takes the address that carries none, and the proof is not read.
        Addressing::Hint => cg
            .ir()
            .element_gep_unchecked(shape, ptr, idx_val, plan.gep_label)?,
        Addressing::Value | Addressing::Place => {
            // The address that makes no claim is named for what it is, so the
            // one GEP in a module without `inbounds` reads as a decision rather
            // than as an omission.
            let label = match proof {
                IndexProof::Bounded(_) => plan.gep_label,
                IndexProof::Unbounded { .. } => labels::LL_UNBOUNDED_INDEX_GEP,
            };
            cg.ir()
                .element_addr(shape, ptr, idx_val, proof, label)?
                .ptr()
        }
    };
    cg.record_gep(key, gep);

    // The element type the address holds is `shape`'s own — the same value the
    // GEP was computed through, so a load or a store at this address cannot ask
    // for a width the addressing did not use.
    Ok(Addr::assume(gep, shape.element_type()))
}
