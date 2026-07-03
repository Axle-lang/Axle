//! `HirStmtKind::FreeArray` lowering — release a dynamic-array
//! buffer with an optional per-element cleanup walk.
//!
//! The variant tag on `ArrayElementCleanup` selects the per-slot
//! shape :
//!
//! * `None` — POD element type. Collapses to a single
//!   `libc::free(ptr)` (same as [`super::free::lower_free`]).
//! * `RefcountDec(class)` — `Shared<U>` element. Codegen emits
//!   `axle_refcount_decrement(slot)` on every non-null slot ; on the
//!   strong count's `== 1` branch it calls U's destructor (when `class`
//!   is `Some` — U has one registered) and then `axle_shared_free(slot)`
//!   before the buffer is freed. `axle_shared_free` only releases the
//!   block, so the dtor call is the compiler's responsibility here.
//! * `DtorThenFree(class)` — user class with a `drop()` destructor. Codegen
//!   emits `<class>::__dtor(slot) + libc::free(slot)` on every
//!   non-null slot before the buffer is freed.
//! * `FreeString` — owned `string` element (a collection's stamped backing
//!   field). Codegen emits `axle_string_free(slot)` on every non-null slot
//!   before the buffer is freed — no dtor branch (a `string` carries no
//!   destructor). The call is safe on a literal (the runtime no-ops on the
//!   static length-tag) and on an unwritten capacity slot (zeroed → null →
//!   skipped by the walk).
//!
//! The walk reads the dynamic-array length from the `i64`
//! immediately above the user-visible pointer — the array layout
//! is `[ i64 capacity | i64 length ] [ T x capacity ]`.

use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::labels;
use axle_codegen_kernel::{expect_int, expect_ptr};
use axle_common::abi::fn_name;
use axle_common::limits::ARRAY_LEN_OFFSET;
use axle_hir::{ArrayElementCleanup, HirExpr};
use inkwell::types::BasicType;
use inkwell::values::PointerValue;
use inkwell::IntPredicate;

/// `FreeArray` lowering. The `element_cleanup` tag drives the per-
/// slot release shape ; the trailing `libc::free(arr_ptr)` is
/// always emitted.
pub(in crate::hir_codegen) fn lower_free_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr_expr: &HirExpr,
    element_cleanup: &ArrayElementCleanup,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(ptr_expr)?;
    let arr_ptr = v.expect_pointer("free_array")?;

    match element_cleanup {
        ArrayElementCleanup::None => {}
        ArrayElementCleanup::RefcountDec(class) => {
            let class = *class;
            emit_element_walk(cg, arr_ptr, move |cg, slot_ptr| {
                emit_refcount_dec_slot(cg, class, slot_ptr)
            })?;
        }
        ArrayElementCleanup::DtorThenFree(class) => {
            let class = *class;
            emit_element_walk(cg, arr_ptr, move |cg, slot_ptr| {
                emit_dtor_then_free(cg, Some(class), slot_ptr)
            })?;
        }
        ArrayElementCleanup::FreeString => {
            emit_element_walk(cg, arr_ptr, emit_free_string_slot)?;
        }
    }

    // The user-visible pointer sits past the `[ capacity | length ]`
    // header; `free` must release the real libc base 16 bytes below it.
    let base = crate::hir_codegen::mem::dynamic_array_alloc_base(cg, arr_ptr)?;
    let sym = cg.abi().resolve_runtime(fn_name::FREE)?;
    RuntimeCall::new(cg, &sym, RuntimeReturn::Void)
        .arg_ptr(base)
        .build(labels::LL_FREE_CALL)?;
    Ok(())
}

/// Per-slot `RefcountDec + drop` shape for `Shared<U>` elements.
/// Mirrors `alloc::refcount::emit_dec_with_drop`: on the last-strong
/// drop (`axle_refcount_decrement` returns `1`) it calls U's destructor
/// — when `class` is `Some` and U has one registered — before
/// `axle_shared_free(slot)`. The runtime's `axle_shared_free` only
/// releases storage and never runs a user destructor, so the dtor call
/// must come from here or U's RAII resources leak on the array's last
/// owning drop.
pub(in crate::hir_codegen) fn emit_refcount_dec_slot<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class: Option<axle_hir::TypeId>,
    slot_ptr: PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    let i32_ty = cg.context.i32_type();
    let dec_sym = cg.abi().resolve_runtime(fn_name::REFCOUNT_DECREMENT)?;
    let free_sym = cg.abi().resolve_runtime(fn_name::SHARED_FREE)?;

    let dec_ret = expect_int(
        RuntimeCall::new(
            cg,
            &dec_sym,
            RuntimeReturn::Basic(i32_ty.as_basic_type_enum()),
        )
        .arg_ptr(slot_ptr)
        .build(labels::LL_REFCOUNT_DEC)?
        .ok_or_else(|| internal_err(msg::REFCOUNT_DEC_VOID_RETURN))?,
        "axle_refcount_decrement returns the i32 strong count",
    )?;

    let parent_fn = cg
        .ir()
        .insert_block()
        .and_then(|bb| bb.get_parent())
        .ok_or_else(|| internal_err(msg::REFCOUNT_DEC_NO_INSERT_BLOCK))?;
    let drop_bb = cg.ir().append_in(parent_fn, labels::LL_REFCOUNT_DROP_BB);
    let end_bb = cg.ir().append_in(parent_fn, labels::LL_REFCOUNT_END_BB);

    let one = i32_ty.const_int(1, false);
    let is_zero =
        cg.ir()
            .int_compare(IntPredicate::EQ, dec_ret, one, labels::LL_REFCOUNT_IS_ZERO)?;
    cg.ir().cond_br(is_zero, drop_bb, end_bb)?;

    cg.ir().position(drop_bb);
    // Run U's destructor before releasing the storage — `axle_shared_free`
    // frees the block but never invokes the user dtor, so without this the
    // element's RAII resources leak on the array's last owning drop. Mirrors
    // the single-object path in `alloc::refcount::emit_dec_with_drop`.
    if let Some(class) = class {
        if let Some(&dtor_fid) = cg.indices.destructors.get(&class) {
            let dtor_fn = cg.resolve_function(dtor_fid)?;
            cg.ir()
                .call(dtor_fn, &[slot_ptr.into()], labels::LL_REFCOUNT_DTOR_CALL)?;
        }
    }
    RuntimeCall::new(cg, &free_sym, RuntimeReturn::Void)
        .arg_ptr(slot_ptr)
        .build(labels::LL_REFCOUNT_FREE_CALL)?;
    cg.ir().br(end_bb)?;

    cg.ir().position(end_bb);
    Ok(())
}

/// Per-slot `axle_string_free` for an owned `string` element. The mirror
/// of [`emit_refcount_dec_slot`] without the last-strong / dtor branch: a
/// `string` carries no refcount header and no user destructor, so the slot
/// is released in one call. The walk only reaches this for a non-null slot
/// (its null-skip), and the runtime's `axle_string_free` no-ops on a
/// literal (the static length-tag), so no guard is needed here.
pub(in crate::hir_codegen) fn emit_free_string_slot<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    slot_ptr: PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    let free_sym = cg.abi().resolve_runtime(fn_name::STRING_FREE)?;
    RuntimeCall::new(cg, &free_sym, RuntimeReturn::Void)
        .arg_ptr(slot_ptr)
        .build(labels::LL_ARR_FREE_STRING_CALL)?;
    Ok(())
}

/// `<class>::__dtor(ptr)` (when `class` is `Some` and a destructor is
/// registered) then `libc::free(ptr)`. The single dtor-then-free path,
/// shared by the `FreeArray` per-slot walk (always `Some(class)` — only
/// `DtorThenFree` reaches it) and the single-object `DropOwnedObject`
/// teardown ([`super::free::lower_drop_owned_object`], where `class` may
/// be `None` for a destructor-less `HeapOwned<T>`).
///
/// The dtor lookup is silent when the class has none registered — only
/// classes with a dtor reach `DtorThenFree`, so a missing entry would
/// surface elsewhere as a sema/codegen drift.
pub(in crate::hir_codegen) fn emit_dtor_then_free<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class: Option<axle_hir::TypeId>,
    ptr: PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    if let Some(class) = class {
        if let Some(&dtor_fid) = cg.indices.destructors.get(&class) {
            let dtor_fn = cg.resolve_function(dtor_fid)?;
            cg.ir()
                .call(dtor_fn, &[ptr.into()], labels::LL_REFCOUNT_DTOR_CALL)?;
        }
    }
    let free_sym = cg.abi().resolve_runtime(fn_name::FREE)?;
    RuntimeCall::new(cg, &free_sym, RuntimeReturn::Void)
        .arg_ptr(ptr)
        .build(labels::LL_FREE_CALL)?;
    Ok(())
}

/// Emit the per-element cleanup loop : load the array length from
/// the `ARRAY_LEN_OFFSET` header slot, iterate `0..len`, load each
/// slot's pointer, run `body` for every non-null slot.
fn emit_element_walk<'ctx, 'hir, F>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arr_ptr: PointerValue<'ctx>,
    mut body: F,
) -> Result<(), CodegenError>
where
    F: FnMut(&mut ProgramCodegen<'ctx, 'hir>, PointerValue<'ctx>) -> Result<(), CodegenError>,
{
    let i64_ty = cg.context.i64_type();
    let opaque_ptr_ty = cg.opaque_ptr_type();

    // Length lives at `ARRAY_LEN_OFFSET` from the user pointer. The
    // shared `header_slot` helper owns the byte-offset GEP and its
    // SAFETY, so the free walk, the header write, and the bounds guard
    // all address the slot through one offset table.
    let len_ptr = crate::hir_codegen::mem::header_slot(
        cg,
        arr_ptr,
        ARRAY_LEN_OFFSET,
        labels::LL_ARR_FREE_LEN_GEP,
    )?;
    let len_val = expect_int(
        cg.ir().load(i64_ty, len_ptr, labels::LL_ARR_FREE_LEN)?,
        "dynamic-array length header is i64",
    )?;

    let parent_fn = cg
        .ir()
        .insert_block()
        .and_then(|bb| bb.get_parent())
        .ok_or_else(|| internal_err(msg::REFCOUNT_DEC_NO_INSERT_BLOCK))?;
    let header_bb = cg.ir().append_in(parent_fn, labels::LL_ARR_FREE_HEADER_BB);
    let body_bb = cg.ir().append_in(parent_fn, labels::LL_ARR_FREE_BODY_BB);
    let cleanup_bb = cg.ir().append_in(parent_fn, labels::LL_ARR_FREE_CLEANUP_BB);
    let cont_bb = cg.ir().append_in(parent_fn, labels::LL_ARR_FREE_CONT_BB);
    let exit_bb = cg.ir().append_in(parent_fn, labels::LL_ARR_FREE_EXIT_BB);

    // Entry-block alloca: `emit_element_walk` can run inside a user loop (a
    // dynamic array declared-and-freed each iteration), so a body-positioned
    // counter slot would re-allocate every iteration and overflow the stack.
    // The per-invocation `store` below re-initialises it to 0.
    let i_slot = cg.build_entry_alloca(i64_ty.into(), labels::LL_ARR_FREE_I_SLOT)?;
    cg.ir().store(i_slot, i64_ty.const_zero())?;
    cg.ir().br(header_bb)?;

    cg.ir().position(header_bb);
    let iv = expect_int(
        cg.ir().load(i64_ty, i_slot, labels::LL_ARR_FREE_IV)?,
        "array cleanup loop counter is i64",
    )?;
    let in_range =
        cg.ir()
            .int_compare(IntPredicate::SLT, iv, len_val, labels::LL_ARR_FREE_IN_RANGE)?;
    cg.ir().cond_br(in_range, body_bb, exit_bb)?;

    cg.ir().position(body_bb);
    // SAFETY: `iv` is bounded by the `SLT iv, len_val` header check above
    // (this block only runs when `iv < len`), and `len_val` was read from
    // the buffer's own length header, so `arr_ptr[iv]` is within the
    // element storage. inkwell's `build_gep` is `unsafe` only as an API
    // boundary — it computes an address without dereferencing.
    let slot_gep = unsafe {
        cg.mcg
            .builder
            .build_gep(opaque_ptr_ty, arr_ptr, &[iv], labels::LL_ARR_FREE_SLOT_GEP)?
    };
    let elem = expect_ptr(
        cg.ir()
            .load(opaque_ptr_ty, slot_gep, labels::LL_ARR_FREE_ELEM)?,
        "array element slot loads a pointer",
    )?;
    let is_null = cg
        .mcg
        .builder
        .build_is_null(elem, labels::LL_ARR_FREE_IS_NULL)?;
    cg.ir().cond_br(is_null, cont_bb, cleanup_bb)?;

    cg.ir().position(cleanup_bb);
    body(cg, elem)?;
    if !cg.current_block_is_terminated() {
        cg.ir().br(cont_bb)?;
    }

    cg.ir().position(cont_bb);
    let next =
        cg.mcg
            .builder
            .build_int_add(iv, i64_ty.const_int(1, false), labels::LL_ARR_FREE_NEXT)?;
    cg.ir().store(i_slot, next)?;
    cg.ir().br(header_bb)?;

    cg.ir().position(exit_bb);
    Ok(())
}
