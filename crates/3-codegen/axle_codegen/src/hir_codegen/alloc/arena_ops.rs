//! The program's half of the arena handoff: the four internal functions that
//! move this program's arena globals in and out of one blob, and the start-up
//! call that hands the runtime their addresses.
//!
//! # Pipeline role
//!
//! The inlined arena fast path accumulates into five `internal` thread-local
//! globals — see [`crate::hir_codegen::alloc::arena_inline`]. The runtime cannot
//! name them: nothing links it to a symbol this program defines, and those
//! globals carry internal linkage besides. So the program offers the runtime
//! four operations over an opaque `blob` instead, registered once from the
//! program entry's prologue through `axle_arena_ops_register`, and the runtime
//! runs one of them around every context switch.
//!
//! The runtime holds the blob as a `*mut u8` and reads no field of it, so the
//! layout is checked by nothing but this module: `save` and `load` must agree
//! on the five slots, and a transposition swaps two arena words while the
//! module verifies. The field order is named once, in [`field`].
//!
//! # Entry / exit invariants
//!
//! Entry: the program entry point, before any user statement, with the builder
//! in its entry block. Exit: four `internal` functions emitting the operations,
//! the registration call made, and the builder back in the entry block.
//!
//! Registered only when some function of the final HIR allocates in the arena
//! ([`crate::hir_codegen::read::program::needs_arena_ops`]) — the condition that
//! also materialises the globals these operations move.

use axle_common::abi::{program_symbol, symbol};
use axle_common::IntBits;

use axle_codegen_kernel::calls::{CallArgs, FnParams};
use axle_codegen_kernel::ir::{Function, Pointer};
use axle_codegen_kernel::regions::{SynthFn, SynthFnPlan};
use axle_codegen_kernel::types::{Packing, Repr, StructRepr};
use axle_codegen_kernel::{calls, downcast};

use crate::error::{msg, CodegenError};
use crate::hir_codegen::alloc::arena_inline;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// The blob's field order, shared by `save` and `load`: the globals'
/// declaration order, which a reader of `--emit=llvm` can check both against.
mod field {
    /// `@axle_arena_cursor` — bytes used in the active chunk.
    pub(super) const CURSOR: u32 = 0;
    /// `@axle_arena_chunk_base` — start of the active chunk.
    pub(super) const CHUNK_BASE: u32 = 1;
    /// `@axle_arena_chunk_end` — the active chunk's offset cap.
    pub(super) const CHUNK_END: u32 = 2;
    /// `@axle_arena_chunks_len` — live chunk count.
    pub(super) const CHUNKS_LEN: u32 = 3;
    /// `@axle_arena_bigs_len` — live big-allocation count.
    pub(super) const BIGS_LEN: u32 = 4;
    /// How many slots the blob holds.
    pub(super) const COUNT: usize = 5;
}

/// The layout of one blob: the five arena globals, in [`field`]'s order.
///
/// The allocation size is read off this type
/// ([`ProgramCodegen::emit_struct_malloc`]), so a sixth field cannot be added
/// here and left out of the malloc.
fn blob_type<'ctx>(cg: &ProgramCodegen<'ctx, '_>) -> StructRepr<'ctx> {
    let i64_ty = cg.types().int(IntBits::B64);
    let ptr_ty = cg.pointer_type();
    let fields: [Repr<'ctx>; field::COUNT] = [
        i64_ty.into(),
        ptr_ty.into(),
        i64_ty.into(),
        i64_ty.into(),
        i64_ty.into(),
    ];
    cg.types().struct_of(&fields, Packing::Padded)
}

/// Hand the runtime the four operations, emitting them first.
///
/// The call comes after the definitions because it passes their addresses: a
/// table built from forward declarations would be a table of declarations, and
/// the runtime calls through it.
pub(in crate::hir_codegen) fn emit_registration(
    cg: &mut ProgramCodegen,
) -> Result<(), CodegenError> {
    let blob_ty = blob_type(cg);
    // Under a state of their own: the entry function's arena cursor slot and
    // caches name values of that function, not of the four being defined.
    let (blob_new, save, load, release) = cg.emit_under_fresh_state(|cg| {
        Ok((
            build_blob_new(cg, blob_ty)?,
            build_save(cg, blob_ty)?,
            build_load(cg, blob_ty)?,
            build_blob_release(cg)?,
        ))
    })?;

    let register = cg.declare_runtime(symbol::ARENA_OPS_REGISTER)?;
    cg.ir().call(
        register,
        &CallArgs::new()
            .and(blob_new.address())
            .and(save.address())
            .and(load.address())
            .and(release.address()),
        labels::LL_ARENA_OPS_REGISTER_CALL,
    )?;
    Ok(())
}

/// `ptr __axle_program_arena_ops_blob_new()` — reserve one zeroed blob.
///
/// Through the heap-aggregate choke point, so a refused allocation aborts with
/// a diagnostic instead of answering null. Zeroed because a fresh blob must
/// describe an *empty* arena, not the previous occupant's chunk table.
fn build_blob_new<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    blob_ty: StructRepr<'ctx>,
) -> Result<Function<'ctx>, CodegenError> {
    let ptr_ty = cg.pointer_type();
    let synth = SynthFn::open(
        &cg.ir(),
        &cg.mcg.module,
        SynthFnPlan {
            name: program_symbol::ARENA_OPS_BLOB_NEW,
            signature: FnParams::new().fn_type(ptr_ty),
            entry: labels::LL_ENTRY_BB,
        },
    )?;

    let blob = cg.emit_struct_malloc(blob_ty)?;
    cg.ir().store(blob, blob_ty.const_zero())?;
    cg.ir().ret(Some(blob.into()))?;

    Ok(synth.close(&cg.ir()))
}

/// `void __axle_program_arena_ops_save(ptr blob)` — move the live arena globals
/// into `blob`.
///
/// Runs on the context being left, immediately before it yields.
fn build_save<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    blob_ty: StructRepr<'ctx>,
) -> Result<Function<'ctx>, CodegenError> {
    let ptr_ty = cg.pointer_type();
    let synth = SynthFn::open(
        &cg.ir(),
        &cg.mcg.module,
        SynthFnPlan {
            name: program_symbol::ARENA_OPS_SAVE,
            signature: FnParams::new().and(ptr_ty).fn_type_void(cg.types()),
            entry: labels::LL_ENTRY_BB,
        },
    )?;
    let blob = blob_parameter(synth.function())?;
    let g = arena_inline::arena_globals(cg)?;

    let cursor = cg
        .ir()
        .load_int_at(g.cursor, labels::LL_ARENA_OPS_SAVE_CURSOR)?;
    cg.ir().store_field(
        blob_ty,
        blob,
        field::CURSOR,
        cursor,
        labels::LL_ARENA_OPS_SAVE_CURSOR_SLOT,
    )?;
    let base = cg
        .ir()
        .load_at(g.chunk_base, labels::LL_ARENA_OPS_SAVE_CHUNK_BASE)?;
    cg.ir().store_field(
        blob_ty,
        blob,
        field::CHUNK_BASE,
        base,
        labels::LL_ARENA_OPS_SAVE_CHUNK_BASE_SLOT,
    )?;
    let end = cg
        .ir()
        .load_int_at(g.chunk_end, labels::LL_ARENA_OPS_SAVE_CHUNK_END)?;
    cg.ir().store_field(
        blob_ty,
        blob,
        field::CHUNK_END,
        end,
        labels::LL_ARENA_OPS_SAVE_CHUNK_END_SLOT,
    )?;
    let chunks = cg
        .ir()
        .load_int_at(g.chunks_len, labels::LL_ARENA_OPS_SAVE_CHUNKS_LEN)?;
    cg.ir().store_field(
        blob_ty,
        blob,
        field::CHUNKS_LEN,
        chunks,
        labels::LL_ARENA_OPS_SAVE_CHUNKS_LEN_SLOT,
    )?;
    let bigs = cg
        .ir()
        .load_int_at(g.bigs_len, labels::LL_ARENA_OPS_SAVE_BIGS_LEN)?;
    cg.ir().store_field(
        blob_ty,
        blob,
        field::BIGS_LEN,
        bigs,
        labels::LL_ARENA_OPS_SAVE_BIGS_LEN_SLOT,
    )?;

    cg.ir().ret(None)?;
    Ok(synth.close(&cg.ir()))
}

/// `void __axle_program_arena_ops_load(ptr blob)` — move `blob`'s words back
/// into the live arena globals.
///
/// The inverse of [`build_save`].
fn build_load<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    blob_ty: StructRepr<'ctx>,
) -> Result<Function<'ctx>, CodegenError> {
    let ptr_ty = cg.pointer_type();
    let synth = SynthFn::open(
        &cg.ir(),
        &cg.mcg.module,
        SynthFnPlan {
            name: program_symbol::ARENA_OPS_LOAD,
            signature: FnParams::new().and(ptr_ty).fn_type_void(cg.types()),
            entry: labels::LL_ENTRY_BB,
        },
    )?;
    let blob = blob_parameter(synth.function())?;
    let g = arena_inline::arena_globals(cg)?;

    let cursor = cg.ir().load_at(
        cg.ir().struct_gep(
            blob_ty,
            blob,
            field::CURSOR,
            labels::LL_ARENA_OPS_LOAD_CURSOR_SLOT,
        )?,
        labels::LL_ARENA_OPS_LOAD_CURSOR,
    )?;
    cg.ir().store_at(g.cursor, cursor)?;
    let base = cg.ir().load_at(
        cg.ir().struct_gep(
            blob_ty,
            blob,
            field::CHUNK_BASE,
            labels::LL_ARENA_OPS_LOAD_CHUNK_BASE_SLOT,
        )?,
        labels::LL_ARENA_OPS_LOAD_CHUNK_BASE,
    )?;
    cg.ir().store_at(g.chunk_base, base)?;
    let end = cg.ir().load_at(
        cg.ir().struct_gep(
            blob_ty,
            blob,
            field::CHUNK_END,
            labels::LL_ARENA_OPS_LOAD_CHUNK_END_SLOT,
        )?,
        labels::LL_ARENA_OPS_LOAD_CHUNK_END,
    )?;
    cg.ir().store_at(g.chunk_end, end)?;
    let chunks = cg.ir().load_at(
        cg.ir().struct_gep(
            blob_ty,
            blob,
            field::CHUNKS_LEN,
            labels::LL_ARENA_OPS_LOAD_CHUNKS_LEN_SLOT,
        )?,
        labels::LL_ARENA_OPS_LOAD_CHUNKS_LEN,
    )?;
    cg.ir().store_at(g.chunks_len, chunks)?;
    let bigs = cg.ir().load_at(
        cg.ir().struct_gep(
            blob_ty,
            blob,
            field::BIGS_LEN,
            labels::LL_ARENA_OPS_LOAD_BIGS_LEN_SLOT,
        )?,
        labels::LL_ARENA_OPS_LOAD_BIGS_LEN,
    )?;
    cg.ir().store_at(g.bigs_len, bigs)?;

    cg.ir().ret(None)?;
    Ok(synth.close(&cg.ir()))
}

/// `void __axle_program_arena_ops_blob_release(ptr blob)` — hand one blob back.
///
/// Pairs with [`build_blob_new`]'s `malloc`; the runtime runs it once, when the
/// context owning the blob is dropped — never while that context is live.
fn build_blob_release<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<Function<'ctx>, CodegenError> {
    let ptr_ty = cg.pointer_type();
    let synth = SynthFn::open(
        &cg.ir(),
        &cg.mcg.module,
        SynthFnPlan {
            name: program_symbol::ARENA_OPS_BLOB_RELEASE,
            signature: FnParams::new().and(ptr_ty).fn_type_void(cg.types()),
            entry: labels::LL_ENTRY_BB,
        },
    )?;
    let blob = blob_parameter(synth.function())?;

    let free_fn = cg.declare_runtime(symbol::FREE)?;
    cg.ir().call(
        free_fn,
        &CallArgs::new().and(blob),
        labels::LL_ARENA_OPS_BLOB_FREE,
    )?;
    cg.ir().ret(None)?;

    Ok(synth.close(&cg.ir()))
}

/// The `blob` parameter of one of the four operations, as a pointer.
fn blob_parameter<'ctx>(f: Function<'ctx>) -> Result<Pointer<'ctx>, CodegenError> {
    Ok(downcast::expect_ptr(
        calls::nth_param(f, 0)?,
        msg::ARENA_OPS_BLOB_PARAM_NOT_PTR,
    )?)
}
