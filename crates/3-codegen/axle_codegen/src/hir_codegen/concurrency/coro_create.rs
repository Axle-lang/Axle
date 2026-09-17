//! `CoroCreate` lowering — the async call site.
//!
//! Calling an `async fn` runs nothing: allocate the coroutine frame
//! (`axle_spawn_args_alloc(sizeof %__AsyncFrame$f)`), stamp
//! `__state = ASYNC_STATE_START` into word 0, move the evaluated
//! arguments into the parameter fields (1..=N — the frame layout is
//! sema's contract, codegen transcribes the indices), and register
//! the resume function with `axle_coro_create`, which hands back the
//! `Future<T>` i64 handle.

use axle_common::abi::{
    symbol, ASYNC_DROP_NONE, ASYNC_DROP_OWNED, ASYNC_DROP_SHARED, ASYNC_DROP_STRING,
    ASYNC_STATE_START,
};
use axle_common::IntBits;
use axle_hir::{AsyncFrameDrop, HirCoroCreate, HirType};

use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::ir::{Int, Pointer, Value};
use axle_codegen_kernel::module;
use axle_codegen_kernel::types::{Packing, PointerRepr, StructRepr};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::dtor;
use crate::hir_codegen::concurrency::raw_alloc::alloc_raw_struct;
use crate::hir_codegen::{read, ProgramCodegen};
use crate::labels;

pub(in crate::hir_codegen) fn coro_create<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cc: &HirCoroCreate,
) -> Result<Value<'ctx>, CodegenError> {
    // Evaluate every argument BEFORE allocating the frame. An argument
    // expression can itself throw — any `may_throw` call plants an unwind
    // branch — and a throw between the allocation and `axle_coro_create`
    // (which is where the runtime takes ownership) would leak the frame,
    // since it is never registered in the task table to be freed. Evaluating
    // first means such a throw unwinds with no frame yet allocated. This
    // mirrors `spawn.rs::lower_spawn_args`, which packs its args before
    // allocating for the same reason.
    let arg_values = cc
        .args
        .iter()
        .map(|arg| cg.lower_expr(arg))
        .collect::<Result<Vec<_>, CodegenError>>()?;
    build_coro_frame_and_register(cg, cc.resume, cc.frame_type, &arg_values)
}

/// Allocate + register a coroutine frame from **pre-evaluated** argument
/// values, returning the `Future<T>` i64 handle. Shared by two call sites:
/// the async call site ([`coro_create`], args = the HIR call args, evaluated
/// in the caller's frame) and the async-spawn thunk
/// ([`super::thunk`], args = the values unpacked from the spawn args struct
/// on the worker thread — `spawn asyncFn(...)`, thread-per-core). The caller
/// evaluates the args first: an arg that throws must unwind with no frame yet
/// allocated (the frame would leak, being unregistered — see [`coro_create`]).
pub(in crate::hir_codegen) fn build_coro_frame_and_register<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    resume: axle_hir::FunctionId,
    frame_type: axle_hir::TypeId,
    arg_values: &[Value<'ctx>],
) -> Result<Value<'ctx>, CodegenError> {
    let frame_st = cg.resolve_struct_type(frame_type)?;
    let size = cg
        .ir()
        .type_size_i64(frame_st, labels::LL_CORO_FRAME_SIZE)
        .map_err(|_| internal_err(msg::CORO_FRAME_NO_SIZE))?;

    let i64_ty = cg.types().int(IntBits::B64);
    let ptr_ty = cg.pointer_type();

    // Frame allocation — same sized 8-aligned heap pair as the spawn
    // args struct; `axle_coro_await` frees it.
    let frame_ptr = alloc_raw_struct(cg, size, labels::LL_CORO_FRAME_ALLOC)?;

    // Word 0: __state = START. The pend / local fields are always
    // written before read by machine construction, so no memset.
    let state_gep = cg
        .ir()
        .struct_gep(frame_st, frame_ptr, 0, labels::LL_CORO_STATE_GEP)?;
    cg.ir().store_at(
        state_gep,
        cg.ir().const_exact(i64_ty, i128::from(ASYNC_STATE_START))?,
    )?;

    // Null every owned frame field so the teardown's release is a no-op until
    // the body assigns one — `frame_pool` recycles frames, so a stale pointer
    // here would be double-freed, and a cancel before the assignment would
    // release garbage. Which fields those are is sema's answer
    // (`async_lowering::release_nulling`), which also nulls each at the release
    // the body performs; this is the same discipline at the other end of the
    // frame's life.
    let hir_fn = read::function::definition(cg, resume)
        .ok_or_else(|| internal_err(msg::CORO_CREATE_NOT_LOWERED))?;
    let frame_drops = hir_fn.async_frame_drops.clone();
    // Cloned (not borrowed) so `hir_fn`'s borrow of `cg.hir` ends here —
    // `result_drop_descriptor` below needs `cg` mutably (to resolve a class
    // destructor), which a still-live `&hir_fn.return_type` would conflict
    // with.
    let return_ty = hir_fn.return_type.clone();
    // The coroutine's *result* is invisible to `drop_insertion`, which only
    // ever sees the frame. Its two release paths are the `await` that hands it
    // to the caller and the `axle_future_cancel` that discards it, so the
    // descriptor below is what a cancel releases through.
    //
    // Classified from `return_type` — the logical element type, kept distinct
    // from the `i64` resume ABI by `effective_return_type` — with the nullable
    // layer peeled, so a resolved value under a `Future<T | null>` signature is
    // still released. The runtime's release primitives are null-safe.
    let (result_kind, result_dtor_ptr) = result_drop_descriptor(cg, &return_ty, ptr_ty)?;
    let null_ptr = ptr_ty.const_null();
    for drop in &frame_drops {
        let gep = cg.ir().struct_gep(
            frame_st,
            frame_ptr,
            drop.field,
            &labels::ll_field_gep(drop.field),
        )?;
        cg.ir().store_at(gep, null_ptr)?;
    }

    // Move the pre-evaluated args into the parameter fields (1..=N). The
    // frame layout is sema's contract; codegen transcribes the indices.
    for (i, value) in arg_values.iter().enumerate() {
        let idx = (i + 1) as u32;
        let gep = cg
            .ir()
            .struct_gep(frame_st, frame_ptr, idx, &labels::ll_field_gep(idx))?;
        cg.ir().store_at(gep, *value)?;
    }

    // Frame-teardown descriptor: one `{offset, kind, dtor}` entry per owned
    // frame field, walked by the runtime on every teardown path (completion /
    // exception / cancel) — see `axle_coro_create`. One global per frame type
    // (deduped by content).
    let (drops_ptr, drops_len) = frame_drops_global(cg, frame_st, resume, &frame_drops)?;

    // Register the machine:
    // axle_coro_create(resume, frame, size, frame_drops, n,
    //                   result_kind, result_dtor).
    let resume_fn = cg
        .mcg
        .functions
        .get(resume.0 as usize)
        .copied()
        .ok_or_else(|| internal_err(msg::CORO_CREATE_NOT_LOWERED))?;
    let create_fn = cg.declare_runtime(symbol::CORO_CREATE)?;
    let resume_ptr = resume_fn.address();
    let call = cg.ir().call(
        create_fn,
        &CallArgs::new()
            .and(resume_ptr)
            .and(frame_ptr)
            .and(size)
            .and(drops_ptr)
            .and(drops_len)
            .and(cg.ir().const_exact(i64_ty, i128::from(result_kind))?)
            .and(result_dtor_ptr),
        labels::LL_CORO_CREATE_CALL,
    )?;
    cg.call_basic_value(call, "axle_coro_create must return an i64")
}

/// Classify the async fn's **result** teardown (see the call-site comment
/// above) into the `(result_kind, result_dtor)` pair `axle_coro_create`
/// passes to the runtime: the discriminant `axle_future_cancel` switches on
/// (`ASYNC_DROP_*`), plus the class destructor's `FunctionValue`
/// pointer for the `SHARED` / `OWNED` kinds — `ptr_ty.const_null()` when the
/// class has none (or the kind doesn't use one). Reads the class id straight
/// off the type (`peel_class_id`) and the destructor through
/// `alloc::dtor::fn_ptr_or_null` — the same emitter `stmt/cleanup.rs`'s
/// `lower_stack_dtor` and `alloc/refcount`'s `emit_refcount_dec_with_drop`
/// go through for the identical "does this class have a dtor" question, so
/// this classification cannot disagree with the normal scope-exit teardown
/// of the same shape.
///
/// Only `String` / `Shared<T>` / `HeapOwned<T>` are covered — an array or
/// other composite `Future<T>` result classifies as `ASYNC_DROP_NONE`
/// (a leak on cancel, never a double-free) until it gets the same treatment.
fn result_drop_descriptor<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    return_ty: &HirType,
    ptr_ty: PointerRepr<'ctx>,
) -> Result<(i64, Pointer<'ctx>), CodegenError> {
    let peeled = return_ty.peel_nullable();
    let (kind, class_id) = match peeled {
        HirType::String => (ASYNC_DROP_STRING, None),
        HirType::HeapShared(_) => (ASYNC_DROP_SHARED, peeled.peel_class_id()),
        HirType::HeapOwned(_) => (ASYNC_DROP_OWNED, peeled.peel_class_id()),
        _ => (ASYNC_DROP_NONE, None),
    };
    let dtor_ptr = dtor::fn_ptr_or_null(cg, class_id, ptr_ty)?;
    Ok((kind, dtor_ptr))
}

/// Materialise (or reuse) the frame-teardown descriptor: one
/// `{ i64 offset; i64 kind; ptr dtor }` entry per owned frame field, returning
/// `(ptr-to-array, N)`. No owned field → `(null, 0)`. One global per frame
/// type, deduped by content.
///
/// The entry layout is [`axle_common::abi`]'s, not this file's: the runtime
/// reads the same bytes with no type to check them against, so a stride the
/// two sides spell differently reads every entry but the first at the wrong
/// address — a release of an arbitrary pointer rather than a link error.
fn frame_drops_global<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    frame_st: StructRepr<'ctx>,
    resume: axle_hir::FunctionId,
    drops: &[AsyncFrameDrop],
) -> Result<(Pointer<'ctx>, Int<'ctx>), CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let ptr_ty = cg.pointer_type();
    if drops.is_empty() {
        return Ok((ptr_ty.const_null(), i64_ty.const_zero()));
    }
    let name = labels::ll_frame_drops(resume.0);
    let global = match cg.mcg.module.global(&name) {
        Some(g) => g,
        None => {
            let mut entries: Vec<Value<'ctx>> = Vec::with_capacity(drops.len());
            for drop in drops {
                // A `None` offset means the field is out of range for the frame
                // — offset 0 (the `__state` word) would be catastrophic, so
                // fail loudly instead of substituting it.
                let off = cg
                    .abi_layout()
                    .offset_of_element(frame_st, drop.field)
                    .ok_or_else(|| internal_err(msg::CORO_FRAME_DROP_FIELD_OUT_OF_RANGE))?;
                let dtor = dtor::fn_ptr_or_null(cg, drop.kind.class(), ptr_ty)?;
                let off = cg.ir().const_exact(i64_ty, i128::from(off))?;
                let kind = cg
                    .ir()
                    .const_exact(i64_ty, i128::from(drop.kind.abi_discriminant()))?;
                entries.push(
                    cg.types()
                        .const_struct(&[off.into(), kind.into(), dtor.into()], Packing::Padded)
                        .into(),
                );
            }
            let entry_ty = cg.types().struct_of(
                &[i64_ty.into(), i64_ty.into(), ptr_ty.into()],
                Packing::Padded,
            );
            let init = cg
                .types()
                .const_array(entry_ty.into(), &entries)
                .ok_or_else(|| internal_err(msg::CORO_FRAME_DROP_FIELD_OUT_OF_RANGE))?;
            // Read through, never compared by address, so two coroutines whose
            // owned fields tear down identically share one table.
            module::define_content_addressed(&cg.mcg.module, &name, init.into())
        }
    };
    Ok((
        global.address(),
        cg.ir().const_exact(i64_ty, drops.len() as i128)?,
    ))
}
