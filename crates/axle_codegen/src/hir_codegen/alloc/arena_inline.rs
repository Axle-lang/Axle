//! Inlined arena fast-path.
//!
//! Replaces the per-`ArenaAlloc` FFI call to `axle_arena_allocate`
//! with bump-pointer instructions emitted directly into the
//! caller's IR. The Rust runtime only sees a call when the active
//! chunk is full (slow path = chunk swap + freelist pop).
//!
//! ## State (three thread-local module globals, lazily created)
//!
//! ```text
//! @axle_arena_cursor     : i64    bytes used in the active chunk
//! @axle_arena_chunk_base : ptr    start of the active chunk
//! @axle_arena_chunk_end  : i64    chunk_base + CHUNK_SIZE
//! ```
//!
//! Each `ArenaAlloc(T)` lowers to:
//!
//! ```text
//! %cur     = load i64, ptr @axle_arena_cursor
//! %aligned = and i64 (add i64 %cur, ALIGN-1), -ALIGN
//! %new_cur = add i64 %aligned, sizeof(T)
//! %end     = load i64, ptr @axle_arena_chunk_end
//! %fits    = icmp ule i64 %new_cur, %end
//! br i1 %fits, label %arena.fast, label %arena.slow
//!
//! arena.fast:
//!   %base = load ptr, ptr @axle_arena_chunk_base
//!   store i64 %new_cur, ptr @axle_arena_cursor
//!   %ptr  = getelementptr i8, ptr %base, i64 %aligned
//!   br label %arena.done
//!
//! arena.slow:
//!   %ptr2 = call ptr @axle_arena_alloc_slow(
//!                 i64 sizeof(T),
//!                 ptr @axle_arena_cursor,
//!                 ptr @axle_arena_chunk_base,
//!                 ptr @axle_arena_chunk_end)
//!   br label %arena.done
//!
//! arena.done:
//!   %alloc = phi ptr [ %ptr, %arena.fast ], [ %ptr2, %arena.slow ]
//! ```
//!
//! At codegen time `sizeof(T)` is a compile-time constant, so the
//! fast path stays inside basic-block-local SSA / mem2reg territory
//! when the surrounding allocations alias the same struct type.

use axle_common::abi::symbol;
use inkwell::basic_block::BasicBlock;
use inkwell::module::{Linkage, Module};
use inkwell::types::{BasicType, BasicTypeEnum};
use inkwell::values::{FunctionValue, GlobalValue, IntValue, PointerValue};
use inkwell::{AddressSpace, IntPredicate};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers::call_site_basic;
use crate::hir_codegen::optimization::intrinsics::assume::intr_assume;
use crate::hir_codegen::{ArenaGlobals, ProgramCodegen};
use crate::labels;

// ─────────────────────────────────────────────────────────────────
// Module-level lazy state
// ─────────────────────────────────────────────────────────────────

/// Return the arena fast-path globals if they have already been
/// created by an `arena_alloc` emission earlier in the module.
/// `None` when no `ArenaAlloc` IR has been lowered yet — callers
/// like the `axle_arena_reset` emission then pass null pointers
/// so the runtime skips the in/out write half.
pub(in crate::hir_codegen) fn arena_globals_if_present<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
) -> Option<ArenaGlobals<'ctx>> {
    cg.mcg.arena_globals
}

/// Lazily create-or-fetch the three arena fast-path globals.
/// Idempotent across allocation sites: every `arena_alloc`
/// emission reuses the same `@axle_arena_cursor` etc.
fn arena_globals<'ctx, 'hir>(cg: &mut ProgramCodegen<'ctx, 'hir>) -> ArenaGlobals<'ctx> {
    if let Some(g) = cg.mcg.arena_globals {
        return g;
    }
    let i64_ty = cg.context.i64_type().as_basic_type_enum();
    let ptr_ty = cg.opaque_ptr_type().as_basic_type_enum();
    let module = &cg.mcg.module;

    let cursor = define_tls_global(module, symbol::ARENA_CURSOR, i64_ty);
    cursor.set_initializer(&cg.context.i64_type().const_zero());

    let chunk_base = define_tls_global(module, symbol::ARENA_CHUNK_BASE, ptr_ty);
    chunk_base.set_initializer(&cg.opaque_ptr_type().const_null());

    let chunk_end = define_tls_global(module, symbol::ARENA_CHUNK_END, i64_ty);
    chunk_end.set_initializer(&cg.context.i64_type().const_zero());

    let g = ArenaGlobals {
        cursor,
        chunk_base,
        chunk_end,
    };
    cg.mcg.arena_globals = Some(g);
    g
}

/// One LLVM `internal thread_local global` for the arena fast path.
/// **INVARIANT — single-module-per-binary.** With `Linkage::Internal`
/// every Axle binary owns its own arena state. A future multi-TU
/// compilation mode that links several Axle modules together would
/// give each module its own globals, desynchronising the chunk pool
/// from the cursor. Open a follow-up before introducing such a mode.
fn define_tls_global<'ctx>(
    module: &Module<'ctx>,
    name: &str,
    ty: BasicTypeEnum<'ctx>,
) -> GlobalValue<'ctx> {
    let g = module.add_global(ty, Some(AddressSpace::default()), name);
    g.set_linkage(Linkage::Internal);
    g.set_thread_local(true);
    g
}

/// Declare-or-fetch the `axle_arena_alloc_slow` external function.
/// Signature: `ptr (i64 size, ptr cursor, ptr base, ptr end)`.
fn slow_path_fn<'ctx, 'hir>(cg: &mut ProgramCodegen<'ctx, 'hir>) -> FunctionValue<'ctx> {
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.opaque_ptr_type();
    let fn_ty = ptr_ty.fn_type(
        &[i64_ty.into(), ptr_ty.into(), ptr_ty.into(), ptr_ty.into()],
        false,
    );
    cg.declare_runtime_fn(symbol::ARENA_ALLOC_SLOW, fn_ty)
}

// ─────────────────────────────────────────────────────────────────
// Per-site emission
// ─────────────────────────────────────────────────────────────────

/// SSA values produced by the bump-pointer prologue, threaded
/// through the fast / slow / merge branches.
struct AllocSites<'ctx> {
    aligned: IntValue<'ctx>,
    new_cur: IntValue<'ctx>,
    fast: BasicBlock<'ctx>,
    slow: BasicBlock<'ctx>,
    done: BasicBlock<'ctx>,
}

/// Emit a `%mark = call i64 @axle_arena_mark()` snapshot of the
/// arena's current state. Paired with [`emit_arena_reset_to_mark`]
/// at every exit edge of a per-iteration-arena-scoped loop body
/// (`HirWhileStmt::arena_per_iteration` & siblings).
pub(in crate::hir_codegen) fn emit_arena_mark<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let ret = crate::hir_codegen::runtime::call_builder::RuntimeCall::new(
        cg,
        symbol::ARENA_MARK,
        crate::hir_codegen::runtime::call_builder::RuntimeReturn::Basic(
            i64_ty.as_basic_type_enum(),
        ),
    )
    .build(labels::LL_ARENA_MARK_CALL)?
    .ok_or_else(|| internal_err(msg::ARENA_MARK_VOID_RETURN))?;
    Ok(ret.into_int_value())
}

/// Emit `call void @axle_arena_reset_to_mark(i64 mark, ptr cursor,
/// ptr base, ptr end)`. The cursor / base / end addresses come
/// from the lazily-created module globals ; if no `ArenaAlloc` was
/// lowered yet the globals don't exist and we pass null pointers
/// so the runtime skips the writeback.
pub(in crate::hir_codegen) fn emit_arena_reset_to_mark<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    mark: IntValue<'ctx>,
) -> Result<(), CodegenError> {
    let null = cg.opaque_ptr_type().const_null();
    let (cursor_ptr, base_ptr, end_ptr) =
        arena_globals_if_present(cg).map_or((null, null, null), |g| {
            (
                g.cursor.as_pointer_value(),
                g.chunk_base.as_pointer_value(),
                g.chunk_end.as_pointer_value(),
            )
        });
    crate::hir_codegen::runtime::call_builder::RuntimeCall::new(
        cg,
        symbol::ARENA_RESET_TO_MARK,
        crate::hir_codegen::runtime::call_builder::RuntimeReturn::Void,
    )
    .arg_int(mark)
    .arg_ptr(cursor_ptr)
    .arg_ptr(base_ptr)
    .arg_ptr(end_ptr)
    .build(labels::LL_ARENA_RESET_TO_MARK_CALL)?;
    Ok(())
}

/// Emit the inlined arena fast-path + slow-path branch for one
/// allocation. Returns the resulting `ptr` (phi merge of the two
/// paths).
pub(in crate::hir_codegen) fn emit_arena_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    size_const: IntValue<'ctx>,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let globals = arena_globals(cg);
    let slow_fn = slow_path_fn(cg);
    let sites = emit_bump_check(cg, &globals, size_const)?;
    let fast_end = emit_fast_path(cg, &globals, &sites)?;
    let slow_end = emit_slow_path(cg, &globals, slow_fn, size_const, &sites)?;
    emit_merge_phi(cg, &sites, fast_end, slow_end)
}

/// Prologue: load cursor + chunk_end, compute `(aligned, new_cur)`,
/// branch to fast/slow based on whether the allocation fits.
/// Allocates the three basic blocks and leaves the builder
/// positioned at the entry side of the conditional branch.
fn emit_bump_check<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    globals: &ArenaGlobals<'ctx>,
    size_const: IntValue<'ctx>,
) -> Result<AllocSites<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let parent_fn = cg
        .mcg
        .builder
        .get_insert_block()
        .and_then(|bb| bb.get_parent())
        .ok_or_else(|| internal_err(msg::ARENA_INLINE_NO_INSERT_BLOCK))?;
    let fast = cg
        .context
        .append_basic_block(parent_fn, labels::LL_ARENA_FAST_BB);
    let slow = cg
        .context
        .append_basic_block(parent_fn, labels::LL_ARENA_SLOW_BB);
    let done = cg
        .context
        .append_basic_block(parent_fn, labels::LL_ARENA_DONE_BB);

    let builder = &cg.mcg.builder;
    let cur = builder
        .build_load(
            i64_ty,
            globals.cursor.as_pointer_value(),
            labels::LL_ARENA_CUR_LOAD,
        )?
        .into_int_value();
    let align_minus_one = i64_ty.const_int(symbol::ARENA_ALIGN - 1, false);
    let neg_align = i64_ty.const_int(!(symbol::ARENA_ALIGN - 1), false);
    let cur_plus = builder.build_int_add(cur, align_minus_one, labels::LL_ARENA_CUR_BUMPED)?;
    let aligned = builder.build_and(cur_plus, neg_align, labels::LL_ARENA_ALIGNED)?;
    let new_cur = builder.build_int_add(aligned, size_const, labels::LL_ARENA_NEW_CUR)?;
    let end = builder
        .build_load(
            i64_ty,
            globals.chunk_end.as_pointer_value(),
            labels::LL_ARENA_END_LOAD,
        )?
        .into_int_value();
    let fits = builder.build_int_compare(IntPredicate::ULE, new_cur, end, labels::LL_ARENA_FITS)?;
    builder.build_conditional_branch(fits, fast, slow)?;

    Ok(AllocSites {
        aligned,
        new_cur,
        fast,
        slow,
        done,
    })
}

/// Fast path: chunk has room. Load `chunk_base`, commit the new
/// cursor, materialise the returned pointer as `chunk_base + aligned`.
fn emit_fast_path<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    globals: &ArenaGlobals<'ctx>,
    sites: &AllocSites<'ctx>,
) -> Result<(BasicBlock<'ctx>, PointerValue<'ctx>), CodegenError> {
    let ptr_ty = cg.opaque_ptr_type();
    let i8_ty = cg.context.i8_type();
    let assume_fn = intr_assume(cg.context, &cg.mcg.module);
    let builder = &cg.mcg.builder;
    builder.position_at_end(sites.fast);
    let base = builder
        .build_load(
            ptr_ty,
            globals.chunk_base.as_pointer_value(),
            labels::LL_ARENA_BASE_LOAD,
        )?
        .into_pointer_value();
    // `@axle_arena_chunk_base` is mutable so `!invariant.load` would
    // be unsound; but the fits ULE check above implies the chunk was
    // initialised, so `base` is non-null for the duration of the fast
    // path. Telling LLVM via @llvm.assume lets downstream null-check
    // elimination drop any redundant `base != null` guards later.
    let is_nonnull = builder.build_is_not_null(base, labels::LL_ARENA_BASE_NONNULL)?;
    builder.build_call(
        assume_fn,
        &[is_nonnull.into()],
        labels::LL_ARENA_BASE_ASSUME,
    )?;
    builder.build_store(globals.cursor.as_pointer_value(), sites.new_cur)?;
    // SAFETY: the `arena.fits` ULE check above guarantees
    // `aligned + size_const <= chunk_end == base + CHUNK_SIZE`, so
    // `base + aligned` stays inside the chunk's allocation —
    // exactly the precondition for `in_bounds_gep`.
    let ptr = unsafe {
        builder.build_in_bounds_gep(i8_ty, base, &[sites.aligned], labels::LL_ARENA_FAST_PTR)?
    };
    builder.build_unconditional_branch(sites.done)?;
    // `position_at_end(sites.fast)` then a single un-branched
    // emission means the active block is still `sites.fast`. We
    // return it as the phi predecessor — re-reading the builder's
    // insert block would be a tautology.
    Ok((sites.fast, ptr))
}

/// Slow path: chunk full or uninitialised. Call into the Rust
/// runtime which pops a freelist chunk (or allocates a new one)
/// and writes back the updated cursor / base / end via the global
/// addresses we pass through.
fn emit_slow_path<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    globals: &ArenaGlobals<'ctx>,
    slow_fn: FunctionValue<'ctx>,
    size_const: IntValue<'ctx>,
    sites: &AllocSites<'ctx>,
) -> Result<(BasicBlock<'ctx>, PointerValue<'ctx>), CodegenError> {
    let builder = &cg.mcg.builder;
    builder.position_at_end(sites.slow);
    let site = builder.build_call(
        slow_fn,
        &[
            size_const.into(),
            globals.cursor.as_pointer_value().into(),
            globals.chunk_base.as_pointer_value().into(),
            globals.chunk_end.as_pointer_value().into(),
        ],
        labels::LL_ARENA_SLOW_PTR,
    )?;
    let ptr = call_site_basic(site)
        .ok_or_else(|| internal_err(msg::ARENA_INLINE_SLOW_VOID))?
        .into_pointer_value();
    builder.build_unconditional_branch(sites.done)?;
    Ok((sites.slow, ptr))
}

/// Merge block: phi the fast/slow result and leave the builder
/// positioned at the merge so the surrounding pipeline (zero-init
/// + ctor) emits on the joined path.
fn emit_merge_phi<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    sites: &AllocSites<'ctx>,
    (fast_end, fast_ptr): (BasicBlock<'ctx>, PointerValue<'ctx>),
    (slow_end, slow_ptr): (BasicBlock<'ctx>, PointerValue<'ctx>),
) -> Result<PointerValue<'ctx>, CodegenError> {
    let ptr_ty = cg.opaque_ptr_type();
    let builder = &cg.mcg.builder;
    builder.position_at_end(sites.done);
    let phi = builder.build_phi(ptr_ty, labels::LL_ARENA_PHI)?;
    phi.add_incoming(&[
        (&fast_ptr as &dyn inkwell::values::BasicValue, fast_end),
        (&slow_ptr as &dyn inkwell::values::BasicValue, slow_end),
    ]);
    Ok(phi.as_basic_value().into_pointer_value())
}
