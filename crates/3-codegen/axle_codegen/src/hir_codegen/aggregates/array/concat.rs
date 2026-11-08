//! `[a, ...b, c]` / `a + b` / `a.concat(b)` (HIR `ArrayConcat`) — build a
//! fresh runtime-sized heap `T[]` by concatenating segments.
//!
//! Entry invariant: `array_ty` is `Array { size: Dynamic, elem }`; sema has
//! already run the homogeneity / operand-kind / copy-ownership checks and
//! stamped `copy_inc` (`Some(class)` **iff** the element type is `Shared<U>`:
//! one `RefcountInc` per copied slot, co-owning the referent, balanced by the
//! scope-exit `FreeArray` `RefcountDec`). Codegen reads the stamp and never
//! peels the element type itself.
//!
//! Emission:
//! 1. Pre-evaluate every operand **once, left to right**: each plain element to
//!    a value, each spread source to its user pointer and runtime length.
//! 2. `total = Σ(1 per plain) + Σ(len per spread)`.
//! 3. Allocate a header-bearing heap buffer through `new_array_core`, the
//!    runtime-count path `new T[n]` uses (a spread total is never a
//!    compile-time constant).
//! 4. Copy each segment in order, threading a write cursor; a `Shared<U>` slot
//!    is `RefcountInc`-ed as it is copied.

use axle_common::IntBits;
use axle_hir::{
    DataInit, HirAllocStrategy, HirArraySegment, HirExpr, HirType, RefcountAtomicity, TypeId,
};

use axle_codegen_kernel::bounds::{InBounds, IndexProof};
use axle_codegen_kernel::compare::Signedness;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Addr, ElemGep, Int, Pointer, Value};
use axle_codegen_kernel::regions::{CountedLoop, CountedLoopLabels};
use axle_codegen_kernel::types::Repr;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::refcount::{self, PointerNullability};
use crate::hir_codegen::ctx::llvm_helpers::ExpectPointer;
use crate::hir_codegen::mem::ObjectHeaders;
use crate::hir_codegen::{array_storage, mem, ProgramCodegen};
use crate::labels;

/// The per-slot co-owning increment a copied element takes: the stamped class
/// (`None` for a scalar, borrowed `string` or trait-object element means no
/// inc), the stamped atomicity, and the null-guard shape. The three travel
/// together from [`array_concat`] into every copied slot.
#[derive(Clone, Copy)]
struct CopyInc {
    class: Option<TypeId>,
    atomicity: RefcountAtomicity,
    nullability: PointerNullability,
}

/// Co-owns one copied slot's referent; a no-op for a `class = None` element.
fn emit_copy_inc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inc: CopyInc,
    v: Value<'ctx>,
) -> Result<(), CodegenError> {
    if inc.class.is_none() {
        return Ok(());
    }
    let ptr = downcast::expect_ptr(v, "a Shared concat element is a pointer")?;
    refcount::emit_refcount_inc_ptr(cg, inc.atomicity, ptr, inc.nullability)
}

/// A segment lowered before the buffer is allocated, so a source with a side
/// effect runs once and in source order.
enum Prepared<'ctx> {
    /// A plain element value, already widened to the element storage type.
    One(Value<'ctx>),
    /// A spread source's element-0 user pointer and its runtime length.
    Spread {
        src_ptr: Pointer<'ctx>,
        len: Int<'ctx>,
    },
}

/// Lowers an `ArrayConcat` to the user pointer (past the `[ capacity | length ]`
/// header) of the fresh buffer, freed once at scope exit by `drop_insertion`'s
/// `FreeArray` / `DropArray`.
pub(in crate::hir_codegen) fn array_concat<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    segments: &[HirArraySegment],
    strategy: HirAllocStrategy,
    copy_inc: Option<TypeId>,
    atomicity: RefcountAtomicity,
    array_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let elem_hir = array_ty
        .array_element()
        .ok_or_else(|| internal_err(msg::index_receiver_not_indexable(array_ty)))?
        .clone();
    let inc = CopyInc {
        class: copy_inc,
        atomicity,
        // A source slot can be null even for a non-nullable `Shared<U>`: sema's
        // `DataInit::Zeroed` clears an owning buffer's capacity (as `array_free` assumes).
        nullability: PointerNullability::MaybeNull,
    };

    let prepared = prepare_segments(cg, segments, &elem_hir)?;
    let total = total_length(cg, &prepared)?;
    let buffer = mem::new_array_core(cg, &elem_hir, total, strategy, DataInit::Uninitialised)?;
    let base = buffer.expect_pointer("array concat buffer")?;

    copy_into(cg, prepared, &elem_hir, base, inc)?;
    Ok(buffer)
}

/// Lowers every operand once, in source order. Nothing is allocated at this point: the
/// buffer's size is unknown until every spread has reported its length.
fn prepare_segments<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    segments: &[HirArraySegment],
    elem_hir: &HirType,
) -> Result<Vec<Prepared<'ctx>>, CodegenError> {
    let mut prepared = Vec::with_capacity(segments.len());

    for seg in segments {
        match seg {
            HirArraySegment::One(e) => {
                let raw = cg.lower_expr(e)?;
                let v = array_storage::widen_to_storage(cg, raw, elem_hir)?;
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

    Ok(prepared)
}

/// One per plain element, plus each spread's runtime length.
fn total_length<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    prepared: &[Prepared<'ctx>],
) -> Result<Int<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let mut total = cg.ir().const_exact(i64_ty, 0)?;

    for p in prepared {
        let add = match p {
            Prepared::One(_) => cg.ir().const_exact(i64_ty, 1)?,
            Prepared::Spread { len, .. } => *len,
        };
        total = cg.ir().int_add(total, add, labels::LL_CONCAT_TOTAL)?;
    }

    Ok(total)
}

/// Copies each segment into `buffer`, threading the write cursor.
///
/// The cursor stays pure SSA: a spread loop stores at `cursor + j` instead of
/// mutating the cursor. The `j` counter is one entry-block slot shared by every
/// spread (a body-positioned alloca would re-allocate per surrounding-loop
/// iteration), opened on the first spread so a literal of plain elements
/// allocates nothing.
fn copy_into<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    prepared: Vec<Prepared<'ctx>>,
    elem_hir: &HirType,
    buffer: Pointer<'ctx>,
    inc: CopyInc,
) -> Result<(), CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let elem_storage = cg.mcg.type_mapper.array_elem_storage_type(elem_hir)?;

    let mut j_slot: Option<Addr<'ctx>> = None;
    let mut cursor = cg.ir().const_exact(i64_ty, 0)?;
    for p in prepared {
        match p {
            Prepared::One(v) => {
                emit_copy_inc(cg, inc, v)?;
                store_slot(
                    cg,
                    buffer,
                    elem_storage,
                    cursor,
                    v,
                    labels::LL_CONCAT_ONE_GEP,
                )?;
                let one = cg.ir().const_exact(i64_ty, 1)?;
                cursor = cg.ir().int_add(cursor, one, labels::LL_CONCAT_CURSOR_ADD)?;
            }
            Prepared::Spread { src_ptr, len } => {
                let slot = match j_slot {
                    Some(slot) => slot,
                    None => *j_slot.insert(cg.entry_slot(i64_ty.into(), labels::LL_CONCAT_J_SLOT)?),
                };
                copy_spread(
                    cg,
                    SpreadCopy {
                        buffer,
                        src: src_ptr,
                        elem_storage,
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

    Ok(())
}

/// The element-0 pointer of a spread source. A dynamic `T[]` lowers to its user
/// pointer; a static `T[N]` lowers to an inline aggregate, spilled to an entry
/// slot so a flat GEP can address its elements (its length comes from
/// `static_array_len`, so no header is consulted).
fn source_base_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    src: Value<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    if let Some(p) = src.as_pointer() {
        return Ok(p);
    }
    let slot = cg.entry_slot(src.repr(), labels::LL_CONCAT_SRC_SPILL)?;
    cg.ir().store_at(slot, src)?;
    Ok(slot.ptr())
}

/// The element count of a spread source: the constant `N` for a static `T[N]`,
/// else the header length read off the already-lowered pointer (the source is
/// not lowered twice).
fn spread_len<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    source: &HirExpr,
    src_ptr: Pointer<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    if let Some(n) = source.ty.static_array_len() {
        return Ok(cg
            .ir()
            .const_exact(cg.types().int(IntBits::B64), i128::from(n))?);
    }
    let len_gep = cg
        .ir()
        .array_len_field(src_ptr, labels::LL_CONCAT_LEN_GEP)?;
    Ok(cg.ir().load_int_at(len_gep, labels::LL_CONCAT_SPREAD_LEN)?)
}

/// Stores `v` at `buffer[idx]` through a flat single-index GEP.
fn store_slot<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer_ptr: Pointer<'ctx>,
    elem_storage_ty: Repr<'ctx>,
    idx: Int<'ctx>,
    v: Value<'ctx>,
    label: &str,
) -> Result<(), CodegenError> {
    let inside = InBounds::assume_static(
        idx,
        "a write offset below `total`: the cursor advances by exactly what each segment \
         contributes, and a spread's `cursor + j` stays under the next cursor because j < len",
    );
    let gep = cg.ir().element_addr(
        ElemGep::Flat(elem_storage_ty),
        buffer_ptr,
        idx,
        IndexProof::Bounded(inside),
        label,
    )?;
    cg.ir().store_at(gep, v)?;
    Ok(())
}

/// One spread segment's copy: source buffer, destination cursor, and the element
/// shape both sides address through. Named because several fields share a type
/// and a transposed pair would go unnoticed at the call site.
struct SpreadCopy<'ctx> {
    /// The destination buffer being assembled.
    buffer: Pointer<'ctx>,
    /// Element 0 of the spread source.
    src: Pointer<'ctx>,
    /// The storage-shaped element type both GEPs stride by.
    elem_storage: Repr<'ctx>,
    /// Where in the destination this segment starts.
    cursor: Int<'ctx>,
    /// How many elements the source holds.
    len: Int<'ctx>,
    /// The refcount increment each copied slot owes, if any.
    inc: CopyInc,
    /// The entry-block counter slot the walk counts in.
    j_slot: Addr<'ctx>,
}

/// Copies `src[j]` into `buffer[cursor + j]` for `j in 0..len`, `RefcountInc`-ing
/// a `Shared<U>` slot (`inc.class = Some(_)`) on the way in.
fn copy_spread<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    spread: SpreadCopy<'ctx>,
) -> Result<(), CodegenError> {
    let walk = CountedLoop::open(
        &cg.ir(),
        spread.j_slot,
        spread.len,
        // A segment length is an element count, never negative.
        Signedness::Unsigned,
        CountedLoopLabels {
            header: labels::LL_CONCAT_COND_BB,
            body: labels::LL_CONCAT_BODY_BB,
            latch: labels::LL_CONCAT_LATCH,
            exit: labels::LL_CONCAT_EXIT_BB,
            iv: labels::LL_CONCAT_JV,
            compare: labels::LL_CONCAT_IN_RANGE,
            next: labels::LL_CONCAT_J_NEXT,
        },
    )?;
    let jv = walk.iv();

    let inside = InBounds::assume_static(
        jv,
        "the counted loop's own header keeps the induction variable in 0..len, the spread source's length",
    );
    let src_gep = cg.ir().element_addr(
        ElemGep::Flat(spread.elem_storage),
        spread.src,
        jv,
        IndexProof::Bounded(inside),
        labels::LL_CONCAT_SRC_GEP,
    )?;
    let elem = cg.ir().load_at(src_gep, labels::LL_CONCAT_ELEM)?;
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
