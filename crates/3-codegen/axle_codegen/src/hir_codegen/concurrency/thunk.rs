//! The internal `i64 (*mut u8)` thunk that runs on the spawned task's own
//! stack or on the OS thread a `Thread` launch started. It unpacks args from
//! the heap struct and frees it, dispatches to the target (free function or
//! `new Class(...)` ctor sequence), settles the result by its stamped fate — a
//! handed-on result is widened to `i64` for the uniform handle ABI, a
//! discarded one is released in place ([`super::discard`]) and the slot
//! carries zero — then releases what the task co-owned or was handed
//! ([`super::handover`]).
//!
//! **Why this bypasses `ModuleCg::declare_function`** — spawn thunks
//! are addressed only by `Function`, never by a HIR
//! `FunctionId`. They live in the LLVM module under a synthesised
//! `__axle_spawn_thunk_<n>` symbol and are captured into the spawn
//! call site at the moment they're built. Going through
//! [`ModuleCg::declare_function`] would push them into
//! `mcg.functions` and shift the `FunctionId.0` index that pass 3
//! relies on. The freeze invariant on `mcg.functions` protects the
//! HIR-level user index; thunks deliberately stay outside it.
//!
//! **Why `build_return` here is not routed through
//! `emit_function_exit`** — `EmitState` (cleanup / finally / arena
//! stacks) belongs to the *outer* function that contains the
//! `spawn` expression, not to the thunk body. Routing the thunk's
//! terminator through the canonical exit chain would emit the
//! outer function's synchronized cleanups inside the thunk, which
//! runs in an execution context of its own, unrelated to that state.
//! The thunk owns no cleanup frame, no try-scope, no arena —
//! a bare `build_return` is the right shape, and the thunk's own
//! cleanup (the `axle_spawn_args_free` of the args struct, the argument
//! releases) is hand-written here precisely because it can't piggy-back on
//! the outer EmitState.

use axle_common::abi::symbol;
use axle_common::IntBits;
use axle_hir::{AsyncDropKind, HirType};

use axle_codegen_kernel::calls::{CallArgs, FnParams};
use axle_codegen_kernel::ir::{Function, Int, Pointer, Value};
use axle_codegen_kernel::regions::{CondBranch, CondBranchLabels, SynthFn, SynthFnPlan};
use axle_codegen_kernel::types::{Repr, StructRepr};
use axle_codegen_kernel::{calls, downcast};

use super::abi64_map::abi64_encoding_of;
use super::thunk_cache::{ResultFate, ThunkKey, ThunkTarget, WalkedRelease};
use super::{coro_create, discard, handover};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::concurrency::raw_alloc::alloc_raw_struct;
use crate::hir_codegen::concurrency::spawn::{SpawnArgsPlan, SpawnKind};
use crate::hir_codegen::concurrency::spawn_args_layout::SpawnArgsLayout;
use crate::hir_codegen::exceptions::post_call_check;
use crate::hir_codegen::runtime::returned;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// What the worker does with its target's value — the codegen reading of the
/// node's stamped `SpawnResult`, carrying the one input each fate needs.
pub(super) enum ThunkResult<'a> {
    /// Widen it into the handle slot, as this type, for the consumer to narrow.
    Handed(&'a HirType),
    /// Release it in place — through the runtime-named kind, or by the walk the
    /// node stamps for a shape no kind names — or leave it when there is none.
    Discarded {
        release: Option<AsyncDropKind>,
        walked: Option<WalkedRelease>,
    },
}

/// What the thunk's target produced, before its fate is applied.
pub(super) enum ThunkValue<'ctx> {
    /// A direct call's or a constructor's own value; `None` for a `void`
    /// target.
    Native(Option<Value<'ctx>>),
    /// A driven coroutine's result, already widened into the slot's `i64` by
    /// `axle_coro_await` — the same widening a `Future<T>` result rides.
    Widened(Int<'ctx>),
}

/// The `internal i64 (*mut u8)` function a launch of this shape runs: it
/// unpacks the args struct and frees it, executes the target (plain call,
/// constructor sequence or driven coroutine), settles the result by `result`,
/// releases what the task was handed, and returns the slot.
///
/// One body per shape ([`super::thunk_cache`]): a launch whose key matches one
/// already built reuses it.
///
/// The body is emitted under a per-function state of its own. The launching
/// frame's — its arena cursor slot, its load caches, its lifetime slots —
/// belongs to another function, and a runtime call or an entry slot emitted
/// here against it would name that function's values from inside this one.
pub(super) fn build_thunk<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    kind: SpawnKind<'ctx>,
    result: ThunkResult<'_>,
    args_plan: &SpawnArgsPlan<'_, 'ctx>,
    args_struct_size: Int<'ctx>,
) -> Result<Function<'ctx>, CodegenError> {
    let key = thunk_key(&kind, &result, args_plan);
    if let Some(built) = cg.mcg.spawn_thunks.find(&key) {
        return Ok(built);
    }
    let thunk =
        cg.emit_under_fresh_state(|cg| emit_thunk(cg, kind, result, args_plan, args_struct_size))?;
    cg.mcg.spawn_thunks.record(key, thunk);
    Ok(thunk)
}

/// What a thunk of this launch is a function of — see [`super::thunk_cache`].
/// The parts are copied because the key outlives the launch site it was read
/// from.
fn thunk_key<'ctx>(
    kind: &SpawnKind<'ctx>,
    result: &ThunkResult<'_>,
    args_plan: &SpawnArgsPlan<'_, 'ctx>,
) -> ThunkKey<'ctx> {
    let target = match kind {
        SpawnKind::Function(target) => ThunkTarget::Call(*target),
        SpawnKind::Constructor { ctor, class_id, .. } => ThunkTarget::Construct(*ctor, *class_id),
        SpawnKind::AsyncCoroutine { resume, frame_type } => {
            ThunkTarget::Drive(*resume, *frame_type)
        }
    };
    let result = match result {
        ThunkResult::Handed(ty) => ResultFate::Handed(HirType::clone(ty)),
        ThunkResult::Discarded { release, walked } => ResultFate::Discarded {
            release: *release,
            walked: walked.clone(),
        },
    };
    ThunkKey {
        target,
        result,
        arg_reprs: args_plan.arg_llvm_tys.clone(),
        arg_tys: args_plan.arg_exprs.iter().map(|a| a.ty.clone()).collect(),
        handover: args_plan.handover.iter().map(|&h| h.clone()).collect(),
    }
}

/// [`build_thunk`]'s body, emitted once per shape.
fn emit_thunk<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    kind: SpawnKind<'ctx>,
    result: ThunkResult<'_>,
    args_plan: &SpawnArgsPlan<'_, 'ctx>,
    args_struct_size: Int<'ctx>,
) -> Result<Function<'ctx>, CodegenError> {
    cg.mcg.thunk_counter += 1;
    let name = symbol::spawn_thunk_name(cg.mcg.thunk_counter);

    let i64_ty = cg.types().int(IntBits::B64);
    let ptr_ty = cg.pointer_type();
    let thunk_ty = FnParams::new().and(ptr_ty).fn_type(i64_ty);
    let synth = SynthFn::open(
        &cg.ir(),
        &cg.mcg.module,
        SynthFnPlan {
            name: &name,
            signature: thunk_ty,
            entry: labels::LL_ENTRY_BB,
        },
    )?;
    let thunk = synth.function();

    let args_ptr = downcast::expect_ptr(
        calls::nth_param(thunk, 0)?,
        "spawn thunk args-struct param is a pointer",
    )?;

    // Every argument is a value once loaded, so the block is released before
    // the target runs rather than pinned for the task's whole life. A zero-arg
    // launch passed null with `size == 0`, which `axle_spawn_args_free` skips.
    let unpacked = unpack_args(cg, args_ptr, &args_plan.arg_llvm_tys)?;
    let free_fn = cg.declare_runtime(symbol::SPAWN_ARGS_FREE)?;
    cg.ir().call(
        free_fn,
        &CallArgs::new().and(args_ptr).and(args_struct_size),
        labels::LL_SPAWN_ARGS_FREE,
    )?;

    let produced = match kind {
        SpawnKind::AsyncCoroutine { resume, frame_type } => {
            // Registered on THIS task's carrier, whose task table and reactor
            // are its own; `axle_coro_await` returns the already-widened `i64`.
            // The frame is freed by the scheduler's teardown.
            let fut =
                coro_create::build_coro_frame_and_register(cg, resume, frame_type, &unpacked)?;
            let fut_handle = returned::narrow::<Int>(fut, symbol::CORO_CREATE)?;
            let await_fn = cg.declare_runtime(symbol::CORO_AWAIT)?;
            let site = cg.ir().call(
                await_fn,
                &CallArgs::new().and(fut_handle),
                labels::LL_SPAWN_ASYNC_AWAIT,
            )?;
            ThunkValue::Widened(returned::of_call(site, symbol::CORO_AWAIT)?)
        }
        SpawnKind::Function(target) => {
            let mut call_args = CallArgs::with_capacity(unpacked.len());
            call_args.extend(unpacked.iter().copied());
            let site = cg
                .ir()
                .call(target, &call_args, labels::LL_SPAWN_BODY_CALL)?;
            ThunkValue::Native(downcast::call_site_basic(site))
        }
        SpawnKind::Constructor {
            ctor,
            struct_ty,
            class_id,
        } => ThunkValue::Native(Some(
            emit_ctor_alloc_call(cg, ctor, struct_ty, &unpacked, class_id)?.into(),
        )),
    };

    let slot = match result {
        ThunkResult::Handed(result_ty) => match produced {
            ThunkValue::Native(value) => widen_call_result(cg, value, result_ty)?,
            ThunkValue::Widened(slot) => slot,
        },
        // Nothing narrows a discarded result, so the slot carries the
        // conventional zero a `void` target leaves there.
        ThunkResult::Discarded { release, walked } => {
            discard::release_discarded(cg, produced, release, walked.as_ref())?;
            i64_ty.const_zero()
        }
    };

    // The task's own references to its arguments end with the target.
    handover::release_handed(cg, &args_plan.handed(&unpacked))?;

    cg.ir().ret(Some(slot.into()))?;

    Ok(synth.close(&cg.ir()))
}

/// Coerce a plain-call / ctor thunk `result` into the `i64` handle value. A
/// result whose [`Abi64Encoding`] is `Boxed` — a `Tuple`, an `Array`, a
/// non-handle `User` — is boxed via `axle_spawn_args_alloc` so it fits in an
/// `i64`, guarded by an in-flight exception poll: when a throw is pending the
/// runtime discards the return value (the thread join `axle_thread_await` and
/// the future consume `try_consume` both restash the exception and answer `0`)
/// before the consumer can unbox it, so boxing would orphan
/// the allocation; the guard returns `i64 0` on that path instead (the
/// args-struct free still runs on the merge path). Every other encoding goes
/// straight through [`widen_value_to_i64`]. Which of the two is the
/// projection's answer, never the type's shape: a stdlib handle class is a
/// `User` whose value already *is* the `i64` handle, and boxing it would put an
/// address where the consumer reads the handle.
fn widen_call_result<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    result: Option<Value<'ctx>>,
    result_ty: &HirType,
) -> Result<Int<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let Some(encoding) = abi64_encoding_of(cg, result_ty) else {
        return Err(internal_err(msg::spawn_widen_value_unmatched(result_ty)));
    };
    if !encoding.needs_box() {
        return widen_value_to_i64(cg, result, result_ty);
    }
    // A raising target returns an undefined value, so the box path is guarded.
    let has_exc = post_call_check::poll_raised(cg)?;

    // An exception already set means the composite result was never produced,
    // so the true edge skips the boxing entirely.
    let region = CondBranch::open(
        &cg.ir(),
        has_exc,
        CondBranchLabels {
            then: labels::LL_THUNK_COMPOSITE_THROW_BB,
            els: labels::LL_THUNK_COMPOSITE_BOX_BB,
            join: labels::LL_THUNK_COMPOSITE_MERGE_BB,
        },
    )?;

    // Throw path: hand back `0` without allocating a box.
    let zero = i64_ty.const_zero();
    let region = region.otherwise(&cg.ir(), Some(zero.into()))?;

    // Box path: the boxing may append blocks of its own, so the edge reaching
    // the φ is wherever the builder ends up rather than this arm's entry.
    let composite_val = result.ok_or_else(|| internal_err(msg::SPAWN_COMPOSITE_RESULT_NONE))?;
    let boxed = box_composite_result(cg, composite_val, result_ty)?;

    let joined = region.seal(
        &cg.ir(),
        i64_ty.into(),
        Some(boxed.into()),
        labels::LL_THUNK_COMPOSITE_PHI,
    )?;
    Ok(downcast::expect_int(
        joined,
        "spawn thunk composite-return phi is i64",
    )?)
}

/// Load every arg from the packed heap struct. Empty arg lists skip
/// the struct dance entirely and return an empty vec.
fn unpack_args<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    args_ptr: Pointer<'ctx>,
    arg_llvm_tys: &[Repr<'ctx>],
) -> Result<Vec<Value<'ctx>>, CodegenError> {
    let layout = SpawnArgsLayout::from_arg_types(cg.types(), arg_llvm_tys);
    if layout.is_empty() {
        return Ok(Vec::new());
    }
    let struct_ty = layout.struct_ty;
    let mut out = Vec::with_capacity(layout.field_tys.len());
    for i in 0..layout.field_tys.len() {
        let field_ptr =
            cg.ir()
                .struct_gep(struct_ty, args_ptr, i as u32, &labels::ll_thunk_arg_ptr(i))?;
        out.push(cg.ir().load_at(field_ptr, &labels::ll_thunk_arg(i))?);
    }
    Ok(out)
}

/// Emit the `malloc + memset + ctor(self, args…)` sequence inside a
/// spawn thunk and return the `self` pointer so the caller can widen
/// it to i64 for the `Future<T>` handle.
fn emit_ctor_alloc_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ctor: Function<'ctx>,
    struct_ty: StructRepr<'ctx>,
    unpacked_args: &[Value<'ctx>],
    class_id: axle_hir::TypeId,
) -> Result<Pointer<'ctx>, CodegenError> {
    // Through the shared choke point, so the thunk's allocation carries the
    // alignment and the byte count every other heap struct does.
    let self_ptr = cg.emit_struct_malloc(struct_ty)?;
    cg.ir().store(self_ptr, struct_ty.const_zero())?;
    // Stamp the most-derived id into the leading RTTI slot before the
    // constructor runs, so a constructor that tests `self is T` or hands `self`
    // to a trait-typed parameter reads its own class. Unlike the guarded `new`
    // path, `class_id` here is always a `SpawnKind::Constructor` class, so a miss
    // means sema and codegen drifted — surface it as `internal_err` rather than
    // an unstamped tag (later wrong-class RTTI dispatch / UB).
    if cg.class_def(class_id).is_none() {
        return Err(internal_err(msg::SPAWN_CTOR_CLASS_LOOKUP_MISS));
    }
    cg.stamp_tag(struct_ty, self_ptr, class_id)?;
    let mut call_args = CallArgs::with_capacity(unpacked_args.len() + 1);
    call_args.push(self_ptr);
    call_args.extend(unpacked_args.iter().copied());
    cg.ir().call(ctor, &call_args, labels::LL_CTOR_CALL)?;
    Ok(self_ptr)
}

/// Convert whatever the thunk produced (via a call or a ctor sequence)
/// into an `i64` suitable for the runtime's uniform handle ABI.
/// `result_ty` is the unwrapped inner type `T` (already peeled from
/// `Future<T>` at the call site in `spawn_expr`).
/// `value == None` represents a `void`-returning target.
///
/// The conversion itself is the kernel's: `abi64_map` decides the encoding
/// and [`FnBuilder::widen_to_abi64`] performs it, so this side and
/// `await_op::narrow_i64_to_hir_type` cannot disagree about a type — they read
/// the same value. What stays here is the half the kernel does not own: a
/// composite too large for the slot is boxed on the heap through
/// `axle_spawn_args_alloc`, and the await side unboxes and frees it.
pub(in crate::hir_codegen) fn widen_value_to_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: Option<Value<'ctx>>,
    result_ty: &HirType,
) -> Result<Int<'ctx>, CodegenError> {
    // A `void` target produces nothing to encode, whatever its declared type
    // says; the slot carries the conventional zero.
    let Some(value) = value else {
        return Ok(cg.types().int(IntBits::B64).const_zero());
    };
    let Some(encoding) = abi64_encoding_of(cg, result_ty) else {
        return Err(internal_err(msg::spawn_widen_value_unmatched(result_ty)));
    };
    if encoding.needs_box() {
        return box_composite_result(cg, value, result_ty);
    }
    Ok(cg
        .ir()
        .widen_to_abi64(value, encoding, labels::LL_SPAWN_RET_ABI64)?)
}

/// Allocate a result box of `size_of(target_ty)` via
/// `axle_spawn_args_alloc`, store the composite SSA value into it, and
/// return the pointer widened to `i64`. The await-side
/// `narrow_i64_to_hir_type` pairs this with an `axle_spawn_args_free`
/// using the same size so the freelist stays balanced.
fn box_composite_result<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: Value<'ctx>,
    target_ty: &HirType,
) -> Result<Int<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let llvm_ty = cg.mcg.type_mapper.map(target_ty)?;
    let size_const = cg
        .ir()
        .type_size_i64(llvm_ty, labels::LL_SPAWN_RET_BOX_SIZE)
        .map_err(|_| internal_err(msg::SPAWN_RETURN_NO_SIZEOF))?;
    let box_ptr = alloc_raw_struct(cg, size_const, labels::LL_SPAWN_RET_BOX_ALLOC)?;
    cg.ir().store(box_ptr, value)?;
    Ok(cg
        .ir()
        .ptr_to_int(box_ptr, i64_ty, labels::LL_SPAWN_RET_PTR_TO_I64)?)
}
