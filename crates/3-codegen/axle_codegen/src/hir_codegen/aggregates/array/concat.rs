//! `[a, ...b, c]` / `a + b` / `a.concat(b)` (HIR `ArrayConcat`) — build a
//! fresh runtime-sized heap `T[]` by concatenating segments.
//!
//! Entry invariant: `array_ty` is `Array { size: Dynamic, elem }`; sema has
//! already run the homogeneity / operand-kind / copy-ownership checks and
//! stamped `copy_inc` (`Some(class)` **iff** the element type is `Shared<U>`
//! — one `RefcountInc` per copied slot, co-owning the referent, balanced by
//! the scope-exit `FreeArray` `RefcountDec`). Codegen reads the stamped
//! fields (CONV-001) and never peels the element type to re-derive them.
//!
//! Emission (all reads are of stamped fields — CONV-001 clean):
//! 1. Pre-evaluate every operand **once, left to right** — each plain
//!    element to a value, each spread source to its user pointer and its
//!    runtime length (read once each).
//! 2. `total = Σ(1 per plain) + Σ(len per spread)`.
//! 3. Allocate a header-bearing heap buffer through the same
//!    `malloc_array_core` runtime-count path `malloc<T>(n)` uses (the tier
//!    is chosen at run time — a spread total is never a compile-time
//!    constant, §7).
//! 4. Copy each segment in order, threading a write cursor; a `Shared<U>`
//!    slot is `RefcountInc`-ed as it is copied.

use axle_codegen_kernel::{
    expect_int, expect_ptr, Addr, CountOrder, CountedLoop, CountedLoopLabels, ElemGep,
};
use axle_common::limits::ARRAY_LEN_OFFSET;
use axle_hir::{HirAllocStrategy, HirArraySegment, HirExpr, HirType, RefcountAtomicity, TypeId};
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::refcount::PointerNullability;
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// The per-slot co-owning increment a copied element takes: the stamped
/// class (`class = None` — scalar / borrowed `string` / trait-object
/// element — means no inc at all), the stamped atomic-vs-plain shape, and
/// the null-guard shape classified off the element type. The three travel
/// together from [`array_concat`] into every copied slot, plain and spread
/// alike.
#[derive(Clone, Copy)]
struct CopyInc {
    class: Option<TypeId>,
    atomicity: RefcountAtomicity,
    nullability: PointerNullability,
}

/// Co-own one copied slot's referent. A no-op for a `class = None` element
/// (nothing refcounted was copied).
///
/// # Errors
/// Propagates the guard / atomicrmw IR-assembly failures.
fn emit_copy_inc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inc: CopyInc,
    v: BasicValueEnum<'ctx>,
) -> Result<(), CodegenError> {
    if inc.class.is_none() {
        return Ok(());
    }
    let ptr = expect_ptr(v, "a Shared concat element is a pointer")?;
    crate::hir_codegen::alloc::refcount::emit_refcount_inc_ptr(
        cg,
        inc.atomicity,
        ptr,
        inc.nullability,
    )
}

/// A pre-evaluated segment: operands are lowered once, in source order,
/// before the buffer is allocated (single-eval + evaluation-order
/// correctness — §3.2).
enum Prepared<'ctx> {
    /// A plain element value, already widened to the element storage type.
    One(BasicValueEnum<'ctx>),
    /// A spread source's element-0 user pointer and its runtime length.
    Spread {
        src_ptr: PointerValue<'ctx>,
        len: IntValue<'ctx>,
    },
}

/// Lower an `ArrayConcat`. Returns the user pointer (past the
/// `[ capacity | length ]` header) of the freshly concatenated buffer,
/// freed once at scope exit by `drop_insertion`'s `FreeArray` / `DropArray`.
pub(in crate::hir_codegen) fn array_concat<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    segments: &[HirArraySegment],
    strategy: HirAllocStrategy,
    copy_inc: Option<TypeId>,
    atomicity: RefcountAtomicity,
    array_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let elem_hir = array_ty
        .array_element()
        .ok_or_else(|| internal_err(msg::index_receiver_not_indexable(array_ty)))?
        .clone();
    let elem_storage_ty = cg.mcg.type_mapper.array_elem_storage_type(&elem_hir)?;
    let i64_ty = cg.context.i64_type();
    let inc = CopyInc {
        class: copy_inc,
        atomicity,
        // A source slot can be null even when the element type is a
        // non-nullable `Shared<U>`: sema's `zero_data` zeroes an owning
        // buffer's capacity. The teardown walk guards on the same reading
        // (`array_free`), and so does the copy that reads those slots.
        nullability: PointerNullability::MaybeNull,
    };

    // 1. Pre-evaluate every operand once, in source order.
    let mut prepared: Vec<Prepared> = Vec::with_capacity(segments.len());
    for seg in segments {
        match seg {
            HirArraySegment::One(e) => {
                let v_raw = cg.lower_expr(e)?;
                let v = crate::hir_codegen::array_storage::widen_to_storage(cg, v_raw, &elem_hir)?;
                prepared.push(Prepared::One(v));
            }
            HirArraySegment::Spread(s) => {
                let src = cg.lower_expr(s)?;
                let src_ptr = source_base_ptr(cg, src)?;
                let len = spread_len(cg, s, src_ptr)?;
                prepared.push(Prepared::Spread { src_ptr, len });
            }
        }
    }

    // 2. total = Σ(1 per plain element) + Σ(len per spread).
    let mut total = cg.ir().const_exact(i64_ty, 0)?;
    for p in &prepared {
        let add = match p {
            Prepared::One(_) => cg.ir().const_exact(i64_ty, 1)?,
            Prepared::Spread { len, .. } => *len,
        };
        total = cg.ir().int_add(total, add, labels::LL_CONCAT_TOTAL)?;
    }

    // 3. Header-bearing heap buffer (runtime count; tier chosen at run time).
    let buffer = crate::hir_codegen::mem::malloc_array_core(cg, &elem_hir, total, strategy, false)?;
    let buffer_ptr = buffer.expect_pointer("array concat buffer")?;

    // A single reused entry-block counter slot serves every spread copy
    // loop (an entry alloca is promoted by mem2reg; a body-positioned one
    // would re-allocate per surrounding-loop iteration).
    let j_slot = if prepared
        .iter()
        .any(|p| matches!(p, Prepared::Spread { .. }))
    {
        Some(Addr::assume(
            cg.build_entry_alloca(i64_ty.into(), labels::LL_CONCAT_J_SLOT)?,
            i64_ty.into(),
        ))
    } else {
        None
    };

    // 4. Copy each segment in order, threading the write cursor (pure SSA:
    // a spread loop keys its store off `cursor + j`, so the cursor is never
    // mutated inside the loop).
    let mut cursor = cg.ir().const_exact(i64_ty, 0)?;
    for p in prepared {
        match p {
            Prepared::One(v) => {
                emit_copy_inc(cg, inc, v)?;
                store_slot(
                    cg,
                    buffer_ptr,
                    elem_storage_ty,
                    cursor,
                    v,
                    labels::LL_CONCAT_ONE_GEP,
                )?;
                cursor = cg.ir().int_add(
                    cursor,
                    cg.ir().const_exact(i64_ty, 1)?,
                    labels::LL_CONCAT_CURSOR_ADD,
                )?;
            }
            Prepared::Spread { src_ptr, len } => {
                let slot = j_slot.ok_or_else(|| internal_err(msg::CONCAT_NO_INSERT_BLOCK))?;
                copy_spread(
                    cg,
                    SpreadCopy {
                        buffer: buffer_ptr,
                        src: src_ptr,
                        elem_storage: elem_storage_ty,
                        cursor,
                        len,
                        inc,
                        j_slot: slot,
                    },
                )?;
                cursor = cg.ir().int_add(cursor, len, labels::LL_CONCAT_CURSOR_ADD)?;
            }
        }
    }
    Ok(buffer)
}

/// The element-0 pointer of a spread source. A dynamic `T[]` / heap buffer
/// lowers directly to its user pointer; a static `T[N]` lowers to an inline
/// aggregate value, which is spilled to an entry-block alloca so its
/// elements become addressable by a flat GEP (the alloca base is the
/// element-0 address; its constant length is read via `static_array_len`, so
/// no header is ever consulted).
fn source_base_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    src: BasicValueEnum<'ctx>,
) -> Result<PointerValue<'ctx>, CodegenError> {
    if let BasicValueEnum::PointerValue(p) = src {
        return Ok(p);
    }
    let slot = cg.build_entry_alloca(src.get_type(), labels::LL_CONCAT_SRC_SPILL)?;
    cg.ir().store(slot, src)?;
    Ok(slot)
}

/// The runtime element count of a spread source. A static `T[N]` source
/// folds to the constant `N`; a dynamic `T[]` reads the `[ cap | length ]`
/// header once off the already-lowered user pointer (single-eval — the
/// pointer is not re-lowered).
fn spread_len<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    source: &HirExpr,
    src_ptr: PointerValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    if let Some(n) = source.ty.static_array_len() {
        return Ok(cg.ir().const_exact(cg.context.i64_type(), i128::from(n))?);
    }
    let len_gep = crate::hir_codegen::mem::header_slot(
        cg,
        src_ptr,
        axle_common::limits::ARRAY_HEADER_SIZE,
        ARRAY_LEN_OFFSET,
        labels::LL_CONCAT_LEN_GEP,
    )?;
    let len = cg.ir().load_at(len_gep, labels::LL_CONCAT_SPREAD_LEN)?;
    Ok(expect_int(len, "dynamic array length loads as an i64")?)
}

/// Store `v` at `buffer[idx]` through a flat single-index GEP off the user
/// pointer.
fn store_slot<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer_ptr: PointerValue<'ctx>,
    elem_storage_ty: BasicTypeEnum<'ctx>,
    idx: IntValue<'ctx>,
    v: BasicValueEnum<'ctx>,
    label: &str,
) -> Result<(), CodegenError> {
    // SAFETY: `idx` is the write cursor, kept in `0..total` by construction
    // (`total` is the summed segment length the buffer was allocated for),
    // and `buffer_ptr` is the element-0 user pointer of that buffer — so a
    // single-index GEP addresses an in-bounds slot; the emitted GEP is a
    // non-dereferencing address computation.
    let gep = unsafe {
        cg.ir()
            .element_gep(ElemGep::Flat(elem_storage_ty), buffer_ptr, idx, label)?
    };
    cg.ir().store(gep, v)?;
    Ok(())
}

/// Emit a `for j in 0..len` loop copying `src[j]` into `buffer[cursor + j]`.
/// A `Shared<U>` slot (`inc.class = Some(_)`) is `RefcountInc`-ed on the way
/// in — co-ownership balanced by the scope-exit `FreeArray` `RefcountDec`.
#[allow(clippy::too_many_arguments)]
/// One spread segment's copy: source buffer, destination cursor, and the
/// element shape both sides address through.
///
/// A named group rather than six positionals — four of them are pointers or
/// `i64`s, and at the call site nothing would catch a transposed pair
/// (CONV-014).
struct SpreadCopy<'ctx> {
    /// The destination buffer being assembled.
    buffer: PointerValue<'ctx>,
    /// Element 0 of the spread source.
    src: PointerValue<'ctx>,
    /// The storage-shaped element type both GEPs stride by.
    elem_storage: BasicTypeEnum<'ctx>,
    /// Where in the destination this segment starts.
    cursor: IntValue<'ctx>,
    /// How many elements the source holds.
    len: IntValue<'ctx>,
    /// The refcount increment each copied slot owes, if any.
    inc: CopyInc,
    /// The entry-block counter slot the walk counts in.
    j_slot: Addr<'ctx>,
}

/// Copy `spread.len` elements from the source into the destination at the
/// running cursor, incrementing each copied `Shared<U>` as it lands.
fn copy_spread<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    spread: SpreadCopy<'ctx>,
) -> Result<(), CodegenError> {
    let walk = CountedLoop::open(
        &cg.ir(),
        spread.j_slot,
        spread.len,
        // A segment length is an element count, never negative.
        CountOrder::Unsigned,
        CountedLoopLabels {
            header: labels::LL_CONCAT_COND_BB,
            body: labels::LL_CONCAT_BODY_BB,
            cont: labels::LL_CONCAT_CONT_BB,
            exit: labels::LL_CONCAT_EXIT_BB,
            iv: labels::LL_CONCAT_JV,
            test: labels::LL_CONCAT_IN_RANGE,
            next: labels::LL_CONCAT_J_NEXT,
        },
    )?;
    let jv = walk.iv();

    // SAFETY: the induction variable is kept in `0..len` by the header's own
    // test, and `spread.src` is the element-0 pointer of the spread source,
    // so the load is in bounds.
    let src_gep = unsafe {
        cg.ir().element_gep(
            ElemGep::Flat(spread.elem_storage),
            spread.src,
            jv,
            labels::LL_CONCAT_SRC_GEP,
        )?
    };
    let elem = cg
        .ir()
        .load(spread.elem_storage, src_gep, labels::LL_CONCAT_ELEM)?;
    emit_copy_inc(cg, spread.inc, elem)?;

    let dst_idx = cg
        .ir()
        .int_add(spread.cursor, jv, labels::LL_CONCAT_DST_IDX)?;
    store_slot(
        cg,
        spread.buffer,
        spread.elem_storage,
        dst_idx,
        elem,
        labels::LL_CONCAT_DST_GEP,
    )?;

    Ok(walk.close(&cg.ir())?)
}
