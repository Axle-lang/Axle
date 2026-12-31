//! `HirStmtKind::FreeArray` lowering — release a dynamic-array buffer with an
//! optional per-element cleanup walk.
//!
//! The walk loads each slot, skips a null one (sparse capacity), runs the
//! per-slot emission the sema-stamped [`ArrayElementCleanup`] tag selects, then
//! releases the buffer. The tag → emission table, and the array layout
//! (`[ capacity | length ] [ T x capacity ]`) the walk reads its length from,
//! are in the memory lifecycle page.
//!
//! A null guard wraps the whole teardown: the walk reads the length header and
//! the base free computes `arr_ptr` less the header, both UB on a null buffer,
//! and a null buffer is reachable (a zero-init'd never-set array field). The
//! buffer's allocator tier is known only at runtime (an owned `T[]` may hold a
//! libc or an mmap'd huge buffer), so the release routes through the tier
//! dispatcher rather than handing an mmap'd buffer to `libc::free`. The walk's
//! length compare is **signed**: the length comes out of the heap header, and a
//! corrupted header with its top bit set must end the walk at once instead of
//! reading as a huge count.

use axle_common::abi::symbol;
use axle_common::limits::{ARRAY_HEADER_KIND, ARRAY_HEADER_SIZE};
use axle_common::IntBits;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ArrayElementCleanup;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::bounds::{InBounds, IndexProof};
use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::compare::Signedness;
use axle_codegen_llvm_kernel::ir::{Addr, ElemGep, Int, Pointer};
use axle_codegen_llvm_kernel::regions::{
    CountedLoop, CountedLoopLabels, NullGuard, NullGuardLabels,
};
use axle_codegen_llvm_kernel::types::Repr;

use super::refcount::{self, PointerNullability};
use super::tier_resolver::emit_buffer_free;
use super::{dtor, trait_drop, transitions};
use crate::ctx::llvm_helpers::ExpectPointer;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::mem::{
    array_total_bytes, dynamic_array_alloc_base, ArraySize, CountBound, ObjectHeaders,
};
use crate::runtime_call::RuntimeCall;
use crate::stmt::cleanup;
use crate::{ProgramCodegen, ReleaseSize};

/// `HirStmtKind::FreeArray` (scope-exit and field teardown): evaluates
/// `ptr_expr` and delegates to [`lower_free_array_ptr`].
pub(crate) fn lower_free_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr_expr: &HirExpr,
    element_cleanup: &ArrayElementCleanup,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(ptr_expr)?;
    let arr_ptr = v.expect_pointer("free_array")?;
    lower_free_array_ptr(cg, arr_ptr, &ptr_expr.ty, element_cleanup)
}

/// Releases the array at `arr_ptr` (static type `arr_ty`, an `Array { elem, ..
/// }`): the per-slot walk `element_cleanup` selects, then the tier-correct
/// buffer free, which is always emitted.
///
/// Separate from [`lower_free_array`] so a caller holding the raw union pointer
/// of a `T[]` enum payload (`stmt::drop_enum`) reuses the walk with no HIR
/// expression to lower.
pub(crate) fn lower_free_array_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arr_ptr: Pointer<'ctx>,
    arr_ty: &HirType,
    element_cleanup: &ArrayElementCleanup,
) -> Result<(), CodegenError> {
    // `free(NULL)` alone would be a no-op, but the header GEP and length read are not.
    let guard = NullGuard::open(&cg.ir(), arr_ptr, null_guard_labels())?;
    match element_cleanup {
        ArrayElementCleanup::None => {}
        ArrayElementCleanup::RefcountDec(class, atomicity) => {
            let class = *class;
            let atomicity = *atomicity;
            emit_element_walk(cg, arr_ptr, move |cg, slot_ptr| {
                // An unwritten capacity slot is zero-initialised (sema's
                // `DataInit::Zeroed` contract), so even a non-nullable `Shared<U>`
                // element can be null here.
                refcount::emit_refcount_dec_with_drop(
                    cg,
                    slot_ptr,
                    class,
                    atomicity,
                    PointerNullability::MaybeNull,
                )
            })?;
        }
        ArrayElementCleanup::DtorThenFree(class) => {
            let class = *class;
            emit_element_walk(cg, arr_ptr, move |cg, slot_ptr| {
                emit_dtor_then_free(cg, Some(class), slot_ptr, FreeDoor::Frame)
            })?;
        }
        ArrayElementCleanup::FreeString => {
            emit_element_walk(cg, arr_ptr, emit_free_string_slot)?;
        }
        ArrayElementCleanup::WeakDec => {
            // Only the weak reference is released; the `U` a live strong owner
            // still holds is never touched.
            emit_element_walk(cg, arr_ptr, transitions::emit_weak_dec_slot)?;
        }
        ArrayElementCleanup::TraitObject(trait_id) => {
            let trait_id = *trait_id;
            emit_element_walk(cg, arr_ptr, move |cg, slot_ptr| {
                // The walk already skipped a null slot.
                trait_drop::release(cg, trait_id, slot_ptr, PointerNullability::NonNull)
            })?;
        }
        ArrayElementCleanup::ValueDtor(struct_id) => {
            let struct_id = *struct_id;
            let slot_ty = value_slot_type(cg, arr_ty)?;
            emit_slot_walk(cg, arr_ptr, slot_ty, move |cg, slot_addr| {
                dtor::emit_if_any(cg, struct_id, slot_addr.ptr())
            })?;
        }
        ArrayElementCleanup::FreeBuffer => {
            let buffer_ty = slot_element_type(arr_ty, msg::BUFFER_SLOT_WALK_NOT_ARRAY)?.clone();
            emit_element_walk(cg, arr_ptr, move |cg, buffer| {
                // The walk already skipped a null slot.
                emit_free_buffer_slot(cg, &buffer_ty, buffer)
            })?;
        }
        ArrayElementCleanup::CancelTask => {
            // A handle is a number: the zero of an unwritten slot names no task.
            let handle_ty = cg.types().int(IntBits::B64);
            emit_slot_walk(cg, arr_ptr, handle_ty.into(), |cg, slot_addr| {
                let handle = cg.ir().load_int_at(slot_addr, labels::LL_ARR_FREE_TASK)?;
                cleanup::emit_cancel_task(cg, handle)
            })?;
        }
    }

    // The user pointer sits past the header; the allocation base is below it.
    let base = dynamic_array_alloc_base(cg, arr_ptr)?;
    free_dynamic_array_buffer(cg, arr_ty, base)?;
    guard.close(&cg.ir())?;
    Ok(())
}

/// The labels every array-buffer release opens its null guard with. One
/// producer, because `FreeArray`, `DropArray` and the `T[]` branch of `free` are
/// the same operation seen from three statements.
pub(crate) fn null_guard_labels() -> NullGuardLabels<'static> {
    NullGuardLabels {
        compare: labels::LL_ARR_FREE_GUARD_NULL,
        work: labels::LL_ARR_FREE_WORK_BB,
        join: labels::LL_ARR_FREE_DONE_BB,
    }
}

/// Releases a dynamic-array backing buffer whose allocator is known only at
/// runtime: an owned `T[]` may hold a libc or an mmap'd huge buffer depending
/// on the size last stored, which no static per-field stamp can carry. Calls
/// `__axle_runtime_huge_free(base, n)`, which `munmap`s a recorded huge mapping
/// and `libc::free`s anything else; the runtime tells them apart by its own
/// mapping record, so `n` is informational (see [`freed_byte_size`]).
///
/// Falls back to a plain libc free when the element type has no sized array
/// storage (unreachable for a real `FreeArray`, whose subject is a dynamic
/// `T[]`).
///
/// Shared with [`super::free::lower_free`] so a hand-written `drop arr` on a
/// dynamic `T[]` takes the same tier dispatcher as the inserted teardown;
/// handing an mmap'd buffer to `libc::free` is the mismatch this rules out.
pub(super) fn free_dynamic_array_buffer<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arr_ty: &HirType,
    base: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    // Without the allocation's byte size, release as libc rather than guess a
    // `munmap` length.
    let Some(elem) = arr_ty.array_element() else {
        return emit_buffer_free(cg, base, None);
    };
    if cg.mcg.type_mapper.array_elem_storage_type(elem).is_err() {
        return emit_buffer_free(cg, base, None);
    }
    let n = freed_byte_size(cg, elem, base)?;
    RuntimeCall::new(cg, symbol::HUGE_FREE)
        .arg(base)
        .arg(n)
        .build(labels::LL_HUGE_FREE_CALL)?;
    Ok(())
}

/// The byte size an array release hands `huge_free`: the one the paired
/// allocation used ([`array_total_bytes`], same formula) when the build reports
/// it ([`ReleaseSize::Reported`]), else constant zero, since the release
/// ignores the argument and recomputing it would be dead work on every
/// teardown.
fn freed_byte_size<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    base: Pointer<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    if cg.opts.freed_size == ReleaseSize::Unreported {
        return Ok(cg.ir().const_exact(i64_ty, 0)?);
    }
    // The capacity slot is the allocation base: `limits` pins
    // `ARRAY_HEADER_SIZE == -ARRAY_CAP_OFFSET`.
    let cap_ty = cg.ir().int_type_of(ARRAY_HEADER_KIND);
    let cap = cg.ir().load(cap_ty, base, labels::LL_ARR_FREE_CAP)?;
    array_total_bytes(
        cg,
        ArraySize {
            count: cap,
            elem,
            header: ARRAY_HEADER_SIZE,
            // The capacity is in the header because an allocation sized it,
            // trapping rather than wrapping.
            bound: CountBound::HeaderRoundTrip,
        },
    )
}

/// Releases an owned `string` slot in one call: a `string` has no refcount
/// header and no destructor. The walk reaches it only for a non-null slot, and
/// `axle_string_free` no-ops on a literal (the static length tag), so no guard
/// is needed.
pub(crate) fn emit_free_string_slot<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    slot_ptr: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    RuntimeCall::new(cg, symbol::STRING_FREE)
        .arg(slot_ptr)
        .build(labels::LL_ARR_FREE_STRING_CALL)?;
    Ok(())
}

/// Releases the inner buffer one slot of a `T[][]` holds, `buffer_ty` its type.
///
/// The slot holds the buffer's user pointer, so the allocation base is a header
/// below it, and the tier is the runtime's to tell — the free a `T[]` binding's
/// own teardown takes. The buffer's own slots owe nothing
/// ([`ArrayElementCleanup::FreeBuffer`]'s contract), so no inner walk runs. The
/// caller has skipped a null slot.
pub(crate) fn emit_free_buffer_slot<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    buffer_ty: &HirType,
    buffer: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    let base = dynamic_array_alloc_base(cg, buffer)?;
    free_dynamic_array_buffer(cg, buffer_ty, base)
}

/// How the trailing `free` of [`emit_dtor_then_free`] is called.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FreeDoor {
    /// Through [`RuntimeCall`], which keeps the enclosing function's arena
    /// cursor in step around the call — every site inside a lowered body.
    Frame,
    /// A plain declared call, for a function holding no arena frame (a spawn
    /// thunk, whose cursor belongs to the launching function).
    Detached,
}

/// Runs `class`'s destructor on `ptr` (when `class` is `Some` and has one), then
/// `libc::free`s it. The single dtor-then-free path of the `FreeArray` walk, the
/// `DropOwnedObject` teardown ([`super::free::lower_drop_owned_object`], `class`
/// possibly `None`) and a spawn thunk's discarded owned result
/// ([`FreeDoor::Detached`]).
///
/// A class with no destructor is skipped: `dtor::emit_if_any` owns that
/// decision, and the allocation is still freed. A class reaches `DtorThenFree`
/// whenever the slot owns a heap instance, destructor or not.
pub(crate) fn emit_dtor_then_free<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class: Option<axle_hir_core::ids::TypeId>,
    ptr: Pointer<'ctx>,
    door: FreeDoor,
) -> Result<(), CodegenError> {
    if let Some(class) = class {
        dtor::emit_if_any(cg, class, ptr)?;
    }
    match door {
        FreeDoor::Frame => {
            RuntimeCall::new(cg, symbol::FREE)
                .arg(ptr)
                .build(labels::LL_FREE_CALL)?;
        }
        FreeDoor::Detached => {
            let free_fn = cg.declare_runtime(symbol::FREE)?;
            cg.ir()
                .call(free_fn, &CallArgs::new().and(ptr), labels::LL_FREE_CALL)?;
        }
    }
    Ok(())
}

/// The storage type of one slot of `arr_ty`, for a walk that addresses the
/// value laid out in the slot rather than a pointer loaded from it.
fn value_slot_type<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    arr_ty: &HirType,
) -> Result<Repr<'ctx>, CodegenError> {
    let elem = slot_element_type(arr_ty, msg::VALUE_SLOT_WALK_NOT_ARRAY)?;
    cg.mcg.type_mapper.array_elem_storage_type(elem)
}

/// The element type of `arr_ty`, or the internal error `not_an_array` names.
///
/// A buffer binding spells its type `T[]` or, once its allocation is routed,
/// as the owning pointer to `T`.
fn slot_element_type<'t>(
    arr_ty: &'t HirType,
    not_an_array: &'static str,
) -> Result<&'t HirType, CodegenError> {
    arr_ty
        .array_element()
        .or_else(|| arr_ty.peel_pointer())
        .ok_or_else(|| internal_err(not_an_array))
}

/// Runs `body` on every non-null slot pointer of `0..len`.
fn emit_element_walk<'ctx, 'hir, F>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arr_ptr: Pointer<'ctx>,
    mut body: F,
) -> Result<(), CodegenError>
where
    F: FnMut(&mut ProgramCodegen<'ctx, 'hir>, Pointer<'ctx>) -> Result<(), CodegenError>,
{
    let opaque_ptr_ty = cg.pointer_type();
    emit_slot_walk(cg, arr_ptr, opaque_ptr_ty.into(), |cg, slot_addr| {
        let elem = cg.ir().load_ptr_at(slot_addr, labels::LL_ARR_FREE_ELEM)?;
        // Unwritten capacity slots are zeroed, so any slot can be null.
        let slot = NullGuard::open(
            &cg.ir(),
            elem,
            NullGuardLabels {
                compare: labels::LL_ARR_FREE_IS_NULL,
                work: labels::LL_ARR_FREE_CLEANUP_BB,
                join: labels::LL_ARR_FREE_SLOT_DONE_BB,
            },
        )?;
        body(cg, elem)?;
        slot.close(&cg.ir())?;
        Ok(())
    })
}

/// Runs `body` on the address of every slot of `0..len`, each `slot_ty` wide,
/// the length read from the `ARRAY_LEN_OFFSET` header slot.
fn emit_slot_walk<'ctx, 'hir, F>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arr_ptr: Pointer<'ctx>,
    slot_ty: Repr<'ctx>,
    mut body: F,
) -> Result<(), CodegenError>
where
    F: FnMut(&mut ProgramCodegen<'ctx, 'hir>, Addr<'ctx>) -> Result<(), CodegenError>,
{
    let i64_ty = cg.types().int(IntBits::B64);

    // The kernel's length door owns the header offset and its SAFETY.
    let len_ptr = cg
        .ir()
        .array_len_field(arr_ptr, labels::LL_ARR_FREE_LEN_GEP)?;
    let len_val = cg.ir().load_int_at(len_ptr, labels::LL_ARR_FREE_LEN)?;

    // Entry-block slot: the walk can run inside a user loop, where a
    // body-positioned alloca would grow the stack per iteration.
    let i_slot = cg.entry_slot(i64_ty.into(), labels::LL_ARR_FREE_I_SLOT)?;
    let walk = CountedLoop::open(
        &cg.ir(),
        i_slot,
        len_val,
        // Signed, unlike the other buffer walks: see the module docs.
        Signedness::Signed,
        CountedLoopLabels {
            header: labels::LL_ARR_FREE_HEADER_BB,
            body: labels::LL_ARR_FREE_BODY_BB,
            latch: labels::LL_ARR_FREE_LATCH,
            exit: labels::LL_ARR_FREE_EXIT_BB,
            iv: labels::LL_ARR_FREE_IV,
            compare: labels::LL_ARR_FREE_IN_RANGE,
            next: labels::LL_ARR_FREE_NEXT,
        },
    )?;
    let iv = walk.iv();
    let inside = InBounds::assume_static(
        iv,
        "the loop header's `iv < len` gates this block, and len was read from the buffer's own \
         length header — which only a header-bearing dynamic array carries, this walk's entry \
         invariant",
    );
    let slot_gep = cg.ir().element_addr(
        ElemGep::Flat(slot_ty),
        arr_ptr,
        iv,
        IndexProof::Bounded(inside),
        labels::LL_ARR_FREE_SLOT_GEP,
    )?;
    body(cg, slot_gep)?;
    walk.close(&cg.ir())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axle_common::abi::symbol;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId, TypeId};
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::ty::{ArraySize, HirType};
    use axle_hir_core::verdict::{ArrayElementCleanup, HirFunctionKind, RefcountAtomicity};

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::{HirField, HirFunction, HirParameter, HirProgram, HirTypeDef};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
    use axle_hir_exports::StdlibMetadata;

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::labels;
    use crate::test_support::function_body;
    use crate::{compile_hir_to_module_with_meta_and_opts, CodegenOptions, ReleaseSize};

    fn sp() -> Span {
        Span::dummy()
    }

    /// `class Cell { n : i32 }`, the element class the walks release.
    fn add_cell_class(hir: &mut HirProgram) -> TypeId {
        hir.add_type(HirTypeDef::Class {
            name: "Cell".into(),
            base: None,
            traits: vec![],
            fields: vec![HirField {
                name: "n".into(),
                ty: HirType::I32,
                span: sp(),
                visibility: Visibility::Public,
            }],
            methods: vec![],
            type_params: vec![],
            type_args: vec![],
            template_id: None,
            span: sp(),
            facts: Default::default(),
        })
    }

    /// `Cell::__dtor(self)`, the destructor the element walk runs before a free.
    fn cell_destructor(cell: TypeId) -> HirFunction {
        HirFunction {
            name: "Cell::__dtor".into(),
            kind: HirFunctionKind::Destructor {
                class: cell,
                self_param: ParamId::new(0),
            },
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "p".into(),
                ty: HirType::Ptr(None),
                ..Default::default()
            }],
            return_type: HirType::Unit,
            effective_return_type: HirType::Unit,
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// `fn release(a : elem[]) { free a's elements and buffer per cleanup }`,
    /// added to `hir`.
    fn add_release_function(
        mut hir: HirProgram,
        element: HirType,
        cleanup: ArrayElementCleanup,
    ) -> HirProgram {
        let buffer_ty = HirType::Array {
            elem: Box::new(element),
            size: ArraySize::Dynamic,
        };
        let buffer = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            buffer_ty.clone(),
            HirExprKind::Param(ParamId::new(0)),
        );
        let release = HirStmt::new(
            HirStmtKind::FreeArray {
                ptr: buffer,
                element_cleanup: cleanup,
            },
            sp(),
        );
        hir.push_function(HirFunction {
            name: "release".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "a".into(),
                ty: buffer_ty,
                ..Default::default()
            }],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![release], sp()),
            span: sp(),
            ..Default::default()
        });
        hir
    }

    /// The body of `release` in the module compiled from `hir` under `opts`.
    fn release_body(hir: &HirProgram, opts: CodegenOptions) -> String {
        let ctx = Context::new();
        let module = compile_hir_to_module_with_meta_and_opts(
            hir,
            &ctx,
            "t",
            &StdlibMetadata::with_defaults(),
            opts,
        )
        .expect("the program compiles");
        module.verify().expect("the emitted IR verifies");
        function_body(&module.ir_text(), "release")
    }

    /// A shared element is released with an atomic decrement.
    #[test]
    fn test_free_array_atomic_shared_elements_release_with_an_atomic_decrement() {
        let mut hir = HirProgram::new();
        let cell = add_cell_class(&mut hir);
        let hir = add_release_function(
            hir,
            HirType::HeapShared(Box::new(HirType::User(cell))),
            ArrayElementCleanup::RefcountDec(Some(cell), RefcountAtomicity::Atomic),
        );
        let body = release_body(&hir, CodegenOptions::default());
        assert!(
            body.contains("atomicrmw sub"),
            "an atomic shared element is decremented atomically — body:\n{body}"
        );
    }

    /// A class proven to stay on one thread drops its elements without atomics.
    #[test]
    fn test_free_array_plain_shared_elements_release_without_atomics() {
        let mut hir = HirProgram::new();
        let cell = add_cell_class(&mut hir);
        let hir = add_release_function(
            hir,
            HirType::HeapShared(Box::new(HirType::User(cell))),
            ArrayElementCleanup::RefcountDec(Some(cell), RefcountAtomicity::Plain),
        );
        let body = release_body(&hir, CodegenOptions::default());
        assert!(
            !body.contains("atomicrmw"),
            "a thread-local shared element needs no atomic decrement — body:\n{body}"
        );
    }

    /// Each string slot is released only when it is non-null: an unwritten
    /// capacity slot is zero, and a free of null is not a release.
    #[test]
    fn test_free_array_string_walk_skips_null_slots() {
        let hir = add_release_function(
            HirProgram::new(),
            HirType::String,
            ArrayElementCleanup::FreeString,
        );
        let body = release_body(&hir, CodegenOptions::default());
        assert!(
            body.contains(labels::LL_ARR_FREE_IS_NULL),
            "the walk tests each slot against null before releasing it — body:\n{body}"
        );
        assert!(
            body.contains(&format!("@{}(", symbol::STRING_FREE)),
            "each non-null slot is released — body:\n{body}"
        );
    }

    /// Each non-null slot of a `T[][]` is a buffer of its own, released through
    /// the same tier dispatcher as the outer buffer.
    #[test]
    fn test_free_array_buffer_walk_frees_each_inner_buffer_then_the_outer_one() {
        let inner = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        };
        let hir = add_release_function(HirProgram::new(), inner, ArrayElementCleanup::FreeBuffer);
        let body = release_body(&hir, CodegenOptions::default());
        assert!(
            body.contains(labels::LL_ARR_FREE_IS_NULL),
            "the walk tests each slot against null before releasing it — body:\n{body}"
        );
        /// The release call sites: one inside the walk, one for the outer buffer.
        const INNER_AND_OUTER: usize = 2;
        let tier_frees = body.matches(&format!("@{}(", symbol::HUGE_FREE)).count();
        assert_eq!(
            tier_frees, INNER_AND_OUTER,
            "one release inside the walk, one for the outer buffer — body:\n{body}"
        );
    }

    /// Without the byte size reported, the buffer is released with a constant
    /// zero and the capacity header is not read.
    #[test]
    fn test_free_array_unreported_size_releases_with_a_zero_byte_count() {
        let hir = add_release_function(HirProgram::new(), HirType::I32, ArrayElementCleanup::None);
        let body = release_body(&hir, CodegenOptions::default());
        assert!(
            body.contains(&format!("@{}(", symbol::HUGE_FREE)),
            "a dynamic buffer is released through the tier dispatcher — body:\n{body}"
        );
        assert!(
            body.contains(", i64 0)"),
            "the release states no size when none is reported — body:\n{body}"
        );
        assert!(
            !body.contains(labels::LL_ARR_FREE_CAP),
            "the capacity header is not read for a size nothing reads — body:\n{body}"
        );
    }

    /// A reported size is recomputed from the capacity header the allocation wrote.
    #[test]
    fn test_free_array_reported_size_reads_the_capacity_header() {
        let hir = add_release_function(HirProgram::new(), HirType::I32, ArrayElementCleanup::None);
        let opts = CodegenOptions {
            freed_size: ReleaseSize::Reported,
            ..Default::default()
        };
        let body = release_body(&hir, opts);
        assert!(
            body.contains(labels::LL_ARR_FREE_CAP),
            "a reported size is computed from the capacity header — body:\n{body}"
        );
    }

    /// A class element's destructor runs over the slot before the slot is freed.
    #[test]
    fn test_free_array_destructor_runs_before_each_element_is_freed() {
        let mut hir = HirProgram::new();
        let cell = add_cell_class(&mut hir);
        hir.push_function(cell_destructor(cell));
        let hir = add_release_function(
            hir,
            HirType::HeapOwned(Box::new(HirType::User(cell))),
            ArrayElementCleanup::DtorThenFree(cell),
        );
        let body = release_body(&hir, CodegenOptions::default());
        let destructor_at = body
            .find("Cell::__dtor")
            .unwrap_or_else(|| panic!("the element destructor is called — body:\n{body}"));
        let free_at = body
            .find(&format!("@{}(", symbol::FREE))
            .unwrap_or_else(|| panic!("the element is freed — body:\n{body}"));
        assert!(
            destructor_at < free_at,
            "the destructor must see the element before free reclaims it — body:\n{body}"
        );
    }

    /// The whole teardown sits behind a null test on the buffer, because a zeroed
    /// field holds no buffer to walk.
    #[test]
    fn test_free_array_guards_the_teardown_against_a_null_buffer() {
        let hir = add_release_function(HirProgram::new(), HirType::I32, ArrayElementCleanup::None);
        let body = release_body(&hir, CodegenOptions::default());
        assert!(
            body.contains(labels::LL_ARR_FREE_GUARD_NULL),
            "the release is guarded by a null test on the buffer — body:\n{body}"
        );
    }
}
