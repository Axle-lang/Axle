//! Shared `arr[i]` GEP dispatcher — used by both the read path
//! ([`super::read::index`]) and the write path
//! (`lvalue::lvalue_ptr` for `HirLValue::Index`) so the two can't
//! diverge. Picks the GEP shape from the receiver type, widens the
//! index to i64, emits the `Checked` bounds guard, and runs per-block
//! GEP/cast CSE.
//!
//! [`HirType::peel_array`](axle_hir_core::ty::HirType::peel_array) /
//! [`HirType::peel_indexable`](axle_hir_core::ty::HirType::peel_indexable) are the
//! canonical type peelers the dispatch uses to pick the right GEP
//! shape.

pub(super) use super::plan::{Addressing, GepPlan};

use axle_common::IntBits;
use axle_hir_core::verdict::{BoundsCheckPolicy, HirLenSource, IndexSignedness};

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::bounds::{InBounds, IndexProof};
use axle_codegen_llvm_kernel::ir::{Addr, ElemGep, Int, LlvmTypeIdentity, Pointer, SsaIdentity};
use axle_codegen_llvm_kernel::{downcast, types};

use super::bounds_trap::{emit_bounds_trap, IndexGuard};
use super::length::load_dynamic_array_len;
use super::plan::GepLabels;
use super::receiver;
use crate::ctx::{CastCacheKey, CastOp, GepBounds, GepCacheKey, GepIndex, GepShape};
use crate::error::{internal_err, msg, CodegenError};
use crate::{labels, ProgramCodegen};

/// One indexed access and every fact sema stamped on it.
///
/// The three stamps travel together through the read path, the write path and
/// the vector builtins, and two of them are same-typed enums whose swap would
/// be silent, so they are grouped rather than threaded positionally.
#[derive(Clone, Copy)]
pub(crate) struct IndexAccess<'a> {
    /// The array place being indexed.
    pub receiver: &'a HirExpr,
    /// The index operand.
    pub idx: &'a HirExpr,
    /// `zext` vs `sext` for the i32 → i64 widening.
    pub idx_signedness: axle_hir_core::verdict::IndexSignedness,
    /// Whether a bounds guard is emitted at all.
    pub check: axle_hir_core::verdict::BoundsCheckPolicy,
    /// Where this receiver's element count lives — the one field that decides
    /// both the length the guard compares against and the GEP source type the
    /// access is addressed through, so the two cannot name different buffers.
    pub len_source: HirLenSource,
}

impl<'a> IndexAccess<'a> {
    /// An access with no guard whose length sema stamped — a vector builtin's
    /// multi-lane `load` / `store`, where a single-element bounds check would be
    /// the wrong question and the intrinsic is unchecked by contract, and the
    /// gather prefetch, which weighs the table against the host's cache by the
    /// same stamp.
    ///
    /// A vector builtin addresses its buffer through a call argument, not an
    /// [`axle_hir::expr::HirIndexExpr`]: its `len_source` is the
    /// `CallEffect::buffer_len` `hir_analyses::len_source` stamped on the call.
    /// `check` is `Elided`, so no guard can disagree with it.
    pub fn unguarded(receiver: &'a HirExpr, idx: &'a HirExpr, len_source: HirLenSource) -> Self {
        IndexAccess {
            receiver,
            idx,
            idx_signedness: IndexSignedness::default(),
            check: BoundsCheckPolicy::Elided,
            len_source,
        }
    }
}

/// Shared GEP computation for `arr[i]` — used by both the read path
/// ([`super::read::index`]) and the write path
/// (`crate::assignment::lvalue::lvalue_ptr` for
/// `HirLValue::Index`), so the write path can't diverge and emit a mismatched
/// `[0, i]` GEP on a pointer-to-scalar.
///
/// Two shapes, picked from the receiver type and the stamped
/// [`IndexAccess::len_source`]:
///
/// * Receiver peels to a static `Array<T, N>`, or its length source is a
///   constant `N` → GEP `[0, i]` on source type `[N x T]`.
/// * Any other pointer wrapper (`HeapOwned<T>`, `HeapShared<T>`, `Borrow<T>`,
///   `Nullable<T>`, `ArenaRef<T>`) → GEP `[i]` on source type `T`.
pub(crate) fn compute_index_gep<'ctx, 'hir>(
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
        // Both emit the nested receiver's index GEP as an lvalue: a hint names
        // a line the write path will reach, and a write *is* the lvalue.
        Addressing::Place | Addressing::Hint => receiver::place_base_ptr(
            cg,
            receiver,
            GepLabels {
                spill: plan.tmp_label,
                index_gep: labels::LL_LV_IDX,
            },
        )?,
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
    idx_signedness: axle_hir_core::verdict::IndexSignedness,
) -> Result<Int<'ctx>, CodegenError> {
    let idx_raw = cg.lower_int(idx)?;
    let i64_ty = cg.types().int(IntBits::B64);
    if idx_raw.repr() == i64_ty {
        return Ok(idx_raw);
    }

    // `zext` when the index is provably non-negative, `sext` otherwise: both give
    // the same 64-bit value for a non-negative i32, but `zext` carries the
    // non-negativity onward so SCEV / IndVarSimplify see the canonical unsigned
    // shape. The signedness is the sema-stamped `idx_signedness`, read here.
    let idx_is_nonneg = matches!(idx_signedness, IndexSignedness::KnownNonNeg);

    // Per-block CSE on the cast itself, keyed on the chosen opcode and the
    // source SSA id, so `arr[i] + brr[i]` reuses one extension across both.
    let cast_key = CastCacheKey {
        op: if idx_is_nonneg {
            CastOp::ZeroExtend
        } else {
            CastOp::SignExtend
        },
        src: idx_raw.ssa_id(),
        dst_width: IntBits::B64.bits(),
    };
    if let Some(cached) = cg.cached_cast(cast_key) {
        return Ok(downcast::expect_int(
            cached,
            "cached widened index is an integer",
        )?);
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
///
/// The `Const(n)` arm guards against the **allocated** element count, and that
/// is the right bound only because Axle gives a buffer no logical length apart
/// from it: `mem::new_array::write_array_header` writes `capacity` and
/// `length` both from the same `count`, and a container's own notion of "how
/// many are live" is a field of the container, never the buffer's.
///
/// A tier that ever allocated spare capacity would break that equality in the
/// dangerous direction: a read of `[live, allocated)` would pass the guard. So
/// the stamp and that writer move together.
fn discharge_bounds<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    idx_val: Int<'ctx>,
    ptr: Pointer<'ctx>,
    check: axle_hir_core::verdict::BoundsCheckPolicy,
    len_source: HirLenSource,
) -> Result<IndexProof<'ctx>, CodegenError> {
    Ok(match (check, len_source) {
        // A compile-time count, from the type or from the declaring local's
        // `static_buf_count`. Comparing against the constant rather than a
        // loaded header is what lets LLVM's SCEV prove `i < N` and drop the
        // guard entirely in a `for i { buf[i] }` loop.
        (BoundsCheckPolicy::Checked, HirLenSource::Const(n)) => {
            let len = cg
                .ir()
                .const_exact(cg.types().int(IntBits::B64), i128::from(n))?;
            IndexProof::Bounded(emit_bounds_trap(
                cg,
                IndexGuard::Index {
                    index: idx_val,
                    len,
                },
            )?)
        }
        (BoundsCheckPolicy::Checked, HirLenSource::Header) => {
            let len_v = load_dynamic_array_len(cg, ptr)?;
            IndexProof::Bounded(emit_bounds_trap(
                cg,
                IndexGuard::Index {
                    index: idx_val,
                    len: len_v,
                },
            )?)
        }

        // No length exists — a scalar `HeapOwned<T>` or raw `ptr<T>`. Reading a
        // header would compare against whatever precedes the allocation, and an
        // `inbounds` here would fold a clean trap into a wrong read.
        (BoundsCheckPolicy::Checked, HirLenSource::Unknown) => IndexProof::Unbounded {
            because: "no length exists for this receiver",
        },

        // Sema proved the bound and elided the guard — a static array's length
        // or a stamped element count. The claim is the compiler's own.
        (BoundsCheckPolicy::Elided, _) => IndexProof::Bounded(InBounds::assume_static(
            idx_val,
            "sema proved the bound and elided the guard",
        )),

        // The author signed for the bound under `unsafe`. The claim rests on
        // that signature, not on anything the compiler proved — and it is a
        // claim the language already lets them make, so it is honoured and
        // named for what it is.
        (BoundsCheckPolicy::Waived, _) => IndexProof::Bounded(InBounds::assume_static(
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
/// trap, and two predicates that merely happen to agree are a drift channel.
/// One field, one decision.
fn gep_shape<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &axle_hir::expr::HirExpr,
    len_source: HirLenSource,
) -> Result<ElemGep<'ctx>, CodegenError> {
    // `peel_array` matches static `T[N]` and dynamic `T[]` alike; only a static
    // array is inline in its parent. A dynamic array lowers to an opaque pointer,
    // where `[0 x T] [0, i]` walks a zero-sized array and corrupts its neighbour.
    if let Some(arr_hir) = receiver.ty.peel_array().filter(|t| t.is_static_array()) {
        return Ok(ElemGep::Inline(downcast::expect_array_type(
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

    let HirLenSource::Const(n) = len_source else {
        // Flat heap `T` buffer: stride by the element type with `[i]`.
        return Ok(ElemGep::Flat(elem_storage));
    };

    // A heap buffer with a sema-constant count (`hir_analyses::len_source`):
    // synthesise `[N x elem]` so LLVM sees the typed shape. Without it
    // LoopVectorize turns a strided-store loop into a slower N-way scatter.
    //
    // `types::array_type_of` refuses a count LLVM cannot carry (a shorter array
    // marks later indexes `inbounds` UB) rather than truncating. Sema rejects
    // such a count first, so this is the door, not a local `try_from`.
    Ok(ElemGep::Inline(types::array_type_of(elem_storage, n)?))
}

/// The GEP itself, reusing the block's if one with the same operands is
/// already there.
///
/// The key is the operands' LLVM identities, and it is sound only within one
/// block — `BlockCacheRegistry::rotate_for_new_block` drops it at every
/// boundary. Without the reuse, `arr[col] = arr[col] + arr[col - 1]` emits
/// three identical `getelementptr inbounds i32, ptr %buf, i32 %col`.
fn emit_or_reuse_gep<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
    idx_val: Int<'ctx>,
    shape: ElemGep<'ctx>,
    proof: IndexProof<'ctx>,
    plan: GepPlan<'_>,
) -> Result<Addr<'ctx>, CodegenError> {
    let key = GepCacheKey {
        base: ptr.ssa_id(),
        index: GepIndex::Value(idx_val.ssa_id()),
        elem_ty: shape.pointee().llvm_type_id(),
        shape: if shape.is_inline() {
            GepShape::Inline
        } else {
            GepShape::Flat
        },

        // A hint's GEP carries no `inbounds`, so the two are different values
        // for the same base and index. Sharing one would hand a hint the
        // stronger claim it deliberately does not make.
        bounds: if matches!(plan.addressing, Addressing::Hint) {
            GepBounds::Hint
        } else {
            GepBounds::Inbounds
        },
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
            cg.ir().element_addr(shape, ptr, idx_val, proof, label)?
        }
    };
    cg.record_gep(key, gep.ptr());
    Ok(gep)
}

#[cfg(test)]
mod tests {
    use axle_common::{DataInit, Mutability};
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::stamp::{PassId, Reason, Stamped};
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::{
        AccessBytes, ArrayCountCheck, ArrayCountProof, BoundsCheckPolicy, HirAllocStrategy,
        HirLenSource, IndexSignedness,
    };

    use axle_hir::expr::{HirArithBinary, HirExpr, HirExprKind, HirIndexExpr, HirNewArray};
    use axle_hir::program::{HirFunction, HirParameter, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::{compile_hir_to_module, labels};

    /// The element count of the heap buffer the repeated reads address.
    const BUFFER_ELEMENTS: u64 = 2;

    fn literal(value: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(value),
        )
    }

    fn param_expr(id: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Param(ParamId::new(id)),
        )
    }

    fn param(id: u32, name: &str, ty: HirType) -> HirParameter {
        HirParameter {
            id: ParamId::new(id),
            name: name.into(),
            ty,
            ..Default::default()
        }
    }

    fn index(
        receiver: HirExpr,
        idx: HirExpr,
        check: BoundsCheckPolicy,
        len_source: HirLenSource,
    ) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(receiver),
                idx: Box::new(idx),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::new(check, PassId::Lowering, Reason::SynthesisedInBounds),
                len_source,
                bytes: AccessBytes::default(),
            }),
        )
    }

    /// `fn f(params) : i32 { return <expr>; }`.
    fn returning(params: Vec<HirParameter>, expr: HirExpr) -> HirProgram {
        let function = HirFunction {
            name: "f".into(),
            params,
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(expr)), Span::dummy())],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(function);
        hir
    }

    fn compile_ir(hir: &HirProgram) -> String {
        let ctx = Context::new();
        let module = compile_hir_to_module(hir, &ctx, "t").expect("the program compiles");
        module.verify().expect("the emitted IR verifies");
        module.ir_text()
    }

    /// `let arr : owned<i32> = new i32[2]; return arr[first] + arr[second];`, both
    /// reads elided against the constant length the local's stamp carries.
    fn heap_buffer_sum_program(first: i128, second: i128) -> HirProgram {
        let arr_ty = HirType::HeapOwned(Box::new(HirType::I32));
        let arr_local = LocalId::new(0);
        let alloc = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            arr_ty.clone(),
            HirExprKind::NewArray(HirNewArray {
                elem: HirType::I32,
                count: Box::new(literal(i128::from(BUFFER_ELEMENTS))),
                strategy: HirAllocStrategy::LibcUnzeroed,
                count_proof: Box::new(ArrayCountProof {
                    check: ArrayCountCheck::None,
                    ..Default::default()
                }),
                data_init: DataInit::Unzeroed,
                supersedes: None,
                confinement: Default::default(),
            }),
        );
        let read = |element: i128| {
            index(
                HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    arr_ty.clone(),
                    HirExprKind::Local(arr_local),
                ),
                literal(element),
                BoundsCheckPolicy::Elided,
                HirLenSource::Const(BUFFER_ELEMENTS),
            )
        };
        let sum = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(read(first)),
                rhs: Box::new(read(second)),
                unified_ty: HirType::I32,
                exactness: Default::default(),
            }),
        );
        let declare = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: arr_local,
                name: "arr".into(),
                ty: arr_ty,
                init: Some(alloc),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        );
        let function = HirFunction {
            name: "sum".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![
                    declare,
                    HirStmt::new(HirStmtKind::Return(Some(sum)), Span::dummy()),
                ],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(function);
        hir
    }

    /// The `[2 x i32]` GEP text the constant-length receiver addresses through.
    fn constant_length_gep_text() -> String {
        format!("getelementptr inbounds [{BUFFER_ELEMENTS} x i32]")
    }

    /// Two reads of one element in one block share the GEP of the first.
    #[test]
    fn test_index_gep_repeated_element_in_a_block_emits_one_gep() {
        let ir = compile_ir(&heap_buffer_sum_program(0, 0));
        assert_eq!(
            ir.matches(&constant_length_gep_text()).count(),
            1,
            "the second read of the same element reuses the first GEP — IR was:\n{ir}",
        );
    }

    /// Reads of distinct elements each address their own element.
    #[test]
    fn test_index_gep_distinct_elements_in_a_block_each_emit_a_gep() {
        let ir = compile_ir(&heap_buffer_sum_program(0, 1));
        assert_eq!(
            ir.matches(&constant_length_gep_text()).count(),
            2,
            "two distinct elements address two GEPs — IR was:\n{ir}",
        );
    }

    /// A scalar heap pointer has no length, so its checked access claims no
    /// bound: no trap is emitted and the GEP carries no `inbounds`.
    #[test]
    fn test_index_gep_scalar_pointer_without_length_claims_no_bound() {
        let pointer_ty = HirType::HeapOwned(Box::new(HirType::I32));
        let access = index(
            param_expr(0, pointer_ty.clone()),
            param_expr(1, HirType::I32),
            BoundsCheckPolicy::Checked,
            HirLenSource::Unknown,
        );
        let ir = compile_ir(&returning(
            vec![param(0, "p", pointer_ty), param(1, "i", HirType::I32)],
            access,
        ));
        assert!(
            !ir.contains("@axle_panic_oob"),
            "with no length to compare against, no bounds trap is emitted — IR was:\n{ir}",
        );
        assert!(
            ir.contains(labels::LL_UNBOUNDED_INDEX_GEP),
            "the unchecked address is named as such — IR was:\n{ir}",
        );
        assert!(
            !ir.contains("getelementptr inbounds i32"),
            "an address with no bound claims no inbounds — IR was:\n{ir}",
        );
    }
}
