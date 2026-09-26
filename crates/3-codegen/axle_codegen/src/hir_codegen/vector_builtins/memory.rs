//! Memory ops: `Load` / `Store` — typed `<NxT>` access at `&buf[i]`,
//! aligned to the **element**, not to the vector — and `StoreCompressed`,
//! which writes only the lanes a mask selects.
//!
//! Both reuse `crate::hir_codegen::mem::compute_index_gep` so static
//! (`T[N]`) and dynamic (`T[]`) backing storage are handled exactly
//! like a scalar `buf[i]` access.
//!
//! ## The alignment written on the access
//!
//! Sema pins `buf` to `elem[]` / `elem[N]` for the same `elem` the lane
//! carries (`vector_builtins::shape::check_array_buf_arg` gates HIR
//! construction on it), and `i` is a free *element* index, so the address is
//! `base + i·sizeof(elem)` and its guaranteed alignment is
//! `gcd(align(base), sizeof(elem))`. Every backing-storage tier aligns the
//! base to at least the element — `ARRAY_HEADER_SIZE` is a multiple of 16, the
//! array builders (`emit_buffer_alloc` / `emit_buffer_realloc` in
//! `mem::malloc_array`) hand `layout::elem_align_bytes` to the allocation call
//! itself, and a static `T[N]` is naturally `alignof(T)` — so the gcd is the
//! element alignment, and that is what both ops write.
//!
//! The two neighbouring claims are both wrong. Claiming the *vector*
//! alignment is unsound for an arbitrary `i`: `f32x8.load(buf, 1)` is
//! 4-aligned, not 32-aligned. Claiming `1` is sound but false — it asserts
//! the address may be odd, which no target can exploit and a strict-align
//! target must legalise against, splitting one `<8 x double>` access into
//! per-byte traffic. Reusing `elem_align_bytes` rather than asking the LLVM
//! lane type is deliberate: it is the *same number* the allocation promised,
//! so the access can never claim more than the buffer was aligned to.
//! An `i8x16` load over the SwissTable's `i8[]` control bytes therefore still
//! reads `align 1` — by the formula, not by a carve-out.
//!
//! Both ops write it through `Instruction::set_alignment`, which is the
//! kernel's *narrowing* door and not its claiming one. The distinction is the
//! whole point: `attributes::align::claimable_align` caps a claim at
//! `MAX_CLAIMABLE_ALIGN`, because stating more than an allocator promised
//! faults. What happens here is the opposite direction — a lane type asks for
//! more than the address has, and the number written is the element's own,
//! which is a scalar width and so already under that ceiling. Routing this
//! through the claim door would cap a number that never reaches the cap and
//! would read as if the risk here were over-claiming.
//!
//! ## Unchecked-access contract (why `BoundsCheckPolicy::Elided`)
//!
//! The three ops — `load`, `store`, `storeCompressed` — pass
//! `BoundsCheckPolicy::Elided` to `compute_index_gep`, so no `axle_panic_oob`
//! guard is emitted: a vector access reads or writes up to `L` lanes from `i`,
//! and a single-element bounds check against `i` would be the wrong shape (it
//! would not cover lanes `i+1..i+L`).
//! The absence of a guard is **not** a shape decision taken by codegen
//! (which would breach CONV-001) — it is an invariant of the builtin's
//! contract that the *emitting sema pass guarantees*:
//!
//! - A user-written `f32x8.load(buf, i)`, `v.store(buf, i)` or
//!   `v.storeCompressed(buf, i, mask)` is explicitly unchecked at the
//!   language level — the programmer owns keeping `i` in range. Only `store`
//!   is ever written by a pass, and only under the precondition below.
//! - The `auto_vectorize` pass only rewrites a scalar store into this
//!   builtin once its `dst_bounds_proven_safe` predicate has proven the
//!   access in-bounds (`hi ≤ static_buf_count(dst)`), i.e. only where
//!   the original scalar store would *also* have been `Elided`. The pass
//!   leaves any loop whose runtime guard it cannot prove redundant
//!   scalar, so vectorising never drops a live `axle_panic_oob` trap.
//!
//! Reading `BoundsCheckPolicy::Elided` here therefore transcribes the
//! caller's verified precondition rather than deciding it.
//!
//! ## The alias tag
//!
//! `load` and `store` carry the `!tbaa` of the buffer's element type, the tag
//! a scalar `buf[i]` states, so they alias the buffer's elements and nothing
//! of another type — an object field read beside a lane store is not reloaded
//! after it. Whether the bytes may state their type at all is sema's verdict,
//! `CallEffect::buffer_bytes`, read here as an index reads its own stamp. A
//! `storeCompressed` is an intrinsic call, which carries no tag.

use axle_hir::{AccessBytes, HirExpr, VectorShape};

use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::compare::IntCmp;
use axle_codegen_kernel::ir::{Instruction, Value};
use axle_codegen_kernel::{downcast, module};

use super::{vec_llvm_ty, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::aggregates::array::elem_align_bytes;
use crate::hir_codegen::mem::{compute_index_gep, GepPlan, IndexAccess};
use crate::hir_codegen::optimization::tbaa::AliasTag;
use crate::labels;

/// The alignment a `<L x T>` access at a free element index `i` is entitled
/// to: the element's own, per the module `//!`.
fn lane_align(cg: &ProgramCodegen<'_, '_>, shape: VectorShape) -> u32 {
    elem_align_bytes(cg, &shape.elem.to_hir_type())
}

/// Element-aligns a lane `access` and, when `bytes` lets it state their type,
/// tags it with the element's alias class — the module `//!`'s two sections.
fn settle_lane_access<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    shape: VectorShape,
    access: Instruction<'ctx>,
    bytes: AccessBytes,
) -> Result<(), CodegenError> {
    if !access.set_alignment(lane_align(cg, shape)) {
        return Err(internal_err(msg::VECTOR_BUILTIN_ALIGN_OVERRIDE_FAILED));
    }
    if AliasTag::of(bytes).states_the_bytes() {
        cg.mcg
            .tbaa
            .attach_lane_access(access, &shape.elem.to_hir_type())?;
    }
    Ok(())
}

/// `Tx<L>.load(buf, i)` — typed `<L x T>` load at `&buf[i]`.
pub(super) fn lower_load<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
    bytes: AccessBytes,
) -> Result<Value<'ctx>, CodegenError> {
    if args.len() != 2 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let buf = &args[0];
    let idx = &args[1];
    // `f32x8.load(buf, i)` reads L lanes from `i`; a single-element
    // bounds guard would be wrong, and the intrinsic is explicitly
    // unchecked. Always elide.
    let access = IndexAccess::unchecked(cg, buf, idx);
    let plan = GepPlan::read(labels::LL_VEC_GEP, labels::LL_VEC_GEP);
    // The bare pointer, and the type is restated on purpose: a lane load reads
    // `N` elements through an address that describes one. That reinterpretation
    // is the builtin's whole contract, so it is the one place a width other than
    // the address's is the right question — `load_at` would ask the wrong one.
    let gep = compute_index_gep(cg, access, plan)?.ptr();
    let vec_ty = vec_llvm_ty(cg, shape)?;
    let loaded = cg.ir().load(vec_ty, gep, labels::LL_VEC_LOAD)?;
    let inst = loaded
        .instruction()
        .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_NO_BASIC_VALUE))?;
    settle_lane_access(cg, shape, inst, bytes)?;
    Ok(loaded.into())
}

/// `Tx<L>.store(buf, i, v)` — typed `<L x T>` store at `&buf[i]`.
/// Returns `Unit` (lowered as the `i8` constant zero).
pub(super) fn lower_store<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
    bytes: AccessBytes,
) -> Result<Value<'ctx>, CodegenError> {
    if args.len() != 3 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let buf = &args[0];
    let idx = &args[1];
    let val_expr = &args[2];
    // Unchecked: `store(buf, i, v)` writes L lanes from `i` (see load).
    let access = IndexAccess::unchecked(cg, buf, idx);
    // A store: the lanes must land in the buffer, not in a copy of it.
    let plan = GepPlan::place(labels::LL_VEC_GEP, labels::LL_VEC_GEP);
    // The bare pointer, for the reason the lane load takes one: `N` lanes are
    // written through an address that describes one element.
    let gep = compute_index_gep(cg, access, plan)?.ptr();
    let val = cg.lower_expr(val_expr)?;
    let inst = cg.ir().store(gep, val)?;
    settle_lane_access(cg, shape, inst, bytes)?;
    // Store returns `Unit`, so value-flow stays uniform with scalar statements.
    Ok(cg.unit_placeholder())
}

/// `v.storeCompressed(buf, i, mask)` — the lanes of `v` whose `mask` lane is
/// non-zero, stored one after another from `&buf[i]` through
/// `llvm.masked.compressstore`. Args `[buf, idx, mask, v]`. Unchecked, on the
/// contract `store` follows; nothing past the selected lanes is written.
pub(super) fn lower_store_compressed<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let [buf, idx, mask, val] = args else {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    };
    let access = IndexAccess::unchecked(cg, buf, idx);
    let plan = GepPlan::place(labels::LL_VEC_GEP, labels::LL_VEC_GEP);
    let gep = compute_index_gep(cg, access, plan)?.ptr();
    let mask = downcast::expect_vector(cg.lower_expr(mask)?, "compress mask is a vector")?;
    let selected = cg.ir().vector_int_compare(
        IntCmp::Ne,
        mask,
        mask.repr().const_zero(),
        labels::LL_VEC_STORE_COMPRESSED_MASK,
    )?;
    let lanes = downcast::expect_vector(cg.lower_expr(val)?, "compressed value is a vector")?;
    let name = module::vector_intrinsic_symbol(
        labels::LL_INTR_COMPRESS_STORE,
        shape.lanes,
        shape.elem.bit_tag(),
    );
    let call_args = CallArgs::new().and(lanes).and(gep).and(selected);
    let signature = call_args.fn_type_void(cg.types())?;
    let store = cg.declare_shaped_fn(&name, signature)?;
    cg.ir().call(store, &call_args, labels::LL_NOOP)?;
    Ok(cg.unit_placeholder())
}
