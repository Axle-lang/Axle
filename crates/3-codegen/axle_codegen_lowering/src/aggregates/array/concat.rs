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

use axle_common::{DataInit, IntBits};
use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{HirAllocStrategy, RefcountAtomicity};

use axle_hir::expr::{HirArraySegment, HirExpr};

use axle_codegen_llvm_kernel::bounds::{InBounds, IndexProof};
use axle_codegen_llvm_kernel::compare::Signedness;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Addr, ElemGep, Int, Pointer, Value};
use axle_codegen_llvm_kernel::regions::{CountedLoop, CountedLoopLabels};
use axle_codegen_llvm_kernel::types::Repr;

use crate::alloc::refcount::{self, PointerNullability};
use crate::ctx::llvm_helpers::ExpectPointer;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::mem::ObjectHeaders;
use crate::{array_storage, mem, ProgramCodegen};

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
pub(crate) fn array_concat<'ctx, 'hir>(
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
    let buffer = mem::new_array_core(cg, &elem_hir, total, strategy, DataInit::Unzeroed)?;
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

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId};
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::ty::ArraySize;

    use axle_hir::expr::HirExprKind;
    use axle_hir::program::{HirField, HirParameter, HirProgram, HirTypeDef};
    use axle_hir::stmt::{HirStmt, HirStmtKind};

    use axle_codegen_llvm_kernel::ir::Context;

    use super::*;
    use crate::compile_hir_to_module;
    use crate::test_support::fn_from_stmts;

    /// Element count of the static source in the spread fixtures.
    const STATIC_SOURCE_LEN: u64 = 3;

    fn i32_array(size: ArraySize) -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size,
        }
    }

    fn literal(value: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(value),
        )
    }

    fn param(ty: &HirType, index: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty.clone(),
            HirExprKind::Param(ParamId::new(index)),
        )
    }

    fn concat(
        array_ty: &HirType,
        segments: Vec<HirArraySegment>,
        copy_inc: Option<TypeId>,
        atomicity: RefcountAtomicity,
    ) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            array_ty.clone(),
            HirExprKind::ArrayConcat {
                segments,
                strategy: HirAllocStrategy::LibcMalloc,
                copy_inc,
                atomicity,
            },
        )
    }

    /// `class Cell { n : i32 }`, the `Shared<U>` element class of the co-own fixtures.
    fn cell_class(hir: &mut HirProgram) -> TypeId {
        hir.push_type(HirTypeDef::Struct {
            name: "Cell".into(),
            fields: vec![HirField {
                name: "n".into(),
                ty: HirType::I32,
                span: Span::dummy(),
                visibility: Visibility::Public,
            }],
            implements: vec![],
            methods: vec![],
            span: Span::dummy(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
        })
    }

    /// Compiles `fn probe(p0 : …, …) : array_ty { return expr; }` over `hir` and
    /// answers the verified IR text.
    fn probe_ir(
        mut hir: HirProgram,
        array_ty: &HirType,
        param_tys: &[HirType],
        expr: HirExpr,
    ) -> String {
        let mut f = fn_from_stmts(
            "probe",
            array_ty.clone(),
            vec![HirStmt::new(HirStmtKind::Return(Some(expr)), Span::dummy())],
        );
        for (i, ty) in param_tys.iter().enumerate() {
            f.params.push(HirParameter {
                id: ParamId::new(i as u32),
                name: format!("p{i}"),
                ty: ty.clone(),
                ..Default::default()
            });
        }
        hir.push_function(f);
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        module.ir_text()
    }

    /// Byte offset of the first `needle` in `ir`; a missing needle fails the test with
    /// the whole IR.
    fn position_of(ir: &str, needle: &str) -> usize {
        ir.find(needle)
            .unwrap_or_else(|| panic!("`{needle}` is missing from:\n{ir}"))
    }

    /// Plain elements land in source order: the second literal's store follows the
    /// first's, so a reordered pre-evaluation would show here.
    #[test]
    fn test_array_concat_plain_elements_store_in_source_order() {
        let array_ty = i32_array(ArraySize::Dynamic);
        let segments = vec![
            HirArraySegment::One(literal(1)),
            HirArraySegment::One(literal(2)),
        ];
        let expr = concat(&array_ty, segments, None, RefcountAtomicity::default());
        let ir = probe_ir(HirProgram::new(), &array_ty, &[], expr);
        assert!(
            position_of(&ir, "store i32 1,") < position_of(&ir, "store i32 2,"),
            "elements must be stored in source order; IR was:\n{ir}"
        );
    }

    /// An empty concatenation sizes a zero-length buffer and writes no element.
    #[test]
    fn test_array_concat_no_segments_stores_no_element() {
        let array_ty = i32_array(ArraySize::Dynamic);
        let expr = concat(&array_ty, vec![], None, RefcountAtomicity::default());
        let ir = probe_ir(HirProgram::new(), &array_ty, &[], expr);
        assert!(
            !ir.contains("store i32 "),
            "an empty concatenation must store no element; IR was:\n{ir}"
        );
    }

    /// A spread of a static `T[N]` source walks it with a counted loop whose compare is
    /// unsigned: a segment length is a count and never negative.
    #[test]
    fn test_array_concat_static_spread_copies_its_source_in_a_counted_loop() {
        let source_ty = i32_array(ArraySize::Static(STATIC_SOURCE_LEN));
        let array_ty = i32_array(ArraySize::Dynamic);
        let segments = vec![HirArraySegment::Spread(param(&source_ty, 0))];
        let expr = concat(&array_ty, segments, None, RefcountAtomicity::default());
        let ir = probe_ir(HirProgram::new(), &array_ty, &[source_ty], expr);
        assert!(
            ir.contains("icmp ult i64"),
            "a spread must copy its source through a counted loop; IR was:\n{ir}"
        );
    }

    /// Plain elements alone need no copy loop, so the loop is paid for only by a spread.
    #[test]
    fn test_array_concat_plain_elements_have_no_copy_loop() {
        let array_ty = i32_array(ArraySize::Dynamic);
        let segments = vec![HirArraySegment::One(literal(1))];
        let expr = concat(&array_ty, segments, None, RefcountAtomicity::default());
        let ir = probe_ir(HirProgram::new(), &array_ty, &[], expr);
        assert!(
            !ir.contains("icmp ult i64"),
            "a plain element must not open a copy loop; IR was:\n{ir}"
        );
    }

    /// A dynamic source has no static length, so its count is read off the header.
    #[test]
    fn test_array_concat_dynamic_spread_reads_the_source_header_length() {
        let source_ty = i32_array(ArraySize::Dynamic);
        let array_ty = i32_array(ArraySize::Dynamic);
        let segments = vec![HirArraySegment::Spread(param(&source_ty, 0))];
        let expr = concat(&array_ty, segments, None, RefcountAtomicity::default());
        let ir = probe_ir(HirProgram::new(), &array_ty, &[source_ty], expr);
        assert!(
            ir.contains("load i64"),
            "the source length must be loaded from its header; IR was:\n{ir}"
        );
    }

    /// Each copied `Shared<U>` slot co-owns its referent, so the class stamp produces
    /// one refcount increment per copied element.
    #[test]
    fn test_array_concat_shared_elements_co_own_each_copy_when_stamped() {
        let mut hir = HirProgram::new();
        let cell = cell_class(&mut hir);
        let shared_ty = HirType::HeapShared(Box::new(HirType::User(cell)));
        let array_ty = HirType::Array {
            elem: Box::new(shared_ty.clone()),
            size: ArraySize::Dynamic,
        };
        let segments = vec![HirArraySegment::One(param(&shared_ty, 0))];
        let expr = concat(&array_ty, segments, Some(cell), RefcountAtomicity::Atomic);
        let ir = probe_ir(hir, &array_ty, &[shared_ty], expr);
        assert!(
            ir.contains("atomicrmw add"),
            "a stamped shared element must take a refcount increment; IR was:\n{ir}"
        );
    }

    /// With no class stamp the elements are plain copies and no refcount is touched.
    #[test]
    fn test_array_concat_shared_elements_take_no_increment_without_a_class() {
        let mut hir = HirProgram::new();
        let cell = cell_class(&mut hir);
        let shared_ty = HirType::HeapShared(Box::new(HirType::User(cell)));
        let array_ty = HirType::Array {
            elem: Box::new(shared_ty.clone()),
            size: ArraySize::Dynamic,
        };
        let segments = vec![HirArraySegment::One(param(&shared_ty, 0))];
        let expr = concat(&array_ty, segments, None, RefcountAtomicity::default());
        let ir = probe_ir(hir, &array_ty, &[shared_ty], expr);
        assert!(
            !ir.contains("atomicrmw"),
            "an unstamped element must be copied without a refcount op; IR was:\n{ir}"
        );
    }

    /// A concatenation whose result type is not an array is sema↔codegen drift, so it
    /// is refused as an internal error and not lowered.
    #[test]
    fn test_array_concat_non_array_result_type_is_refused() {
        let expr = concat(
            &HirType::I32,
            vec![HirArraySegment::One(literal(1))],
            None,
            RefcountAtomicity::default(),
        );
        let f = fn_from_stmts(
            "probe",
            HirType::I32,
            vec![HirStmt::new(HirStmtKind::Return(Some(expr)), Span::dummy())],
        );
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::new();
        assert!(
            compile_hir_to_module(&hir, &ctx, "t").is_err(),
            "a concat typed as a scalar must be refused"
        );
    }
}
