//! `spawn expr` lowering — argument evaluation, packing into a heap
//! struct, and the runtime call to `axle_thread_spawn`
//! (`symbol::THREAD_SPAWN`).
//!
//! The matching thunk that runs on the spawned thread (unpacking
//! the args, dispatching to the target, freeing the struct, widening
//! the result) lives in [`super::thunk`]. The two modules share
//! [`SpawnKind`] and [`SpawnArgsPlan`] — `resolve_target` builds them
//! here and `build_thunk` consumes them across the boundary.

use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::hir_codegen::concurrency::raw_alloc::alloc_raw_struct;
use crate::hir_codegen::concurrency::spawn_args_layout::SpawnArgsLayout;
use crate::hir_codegen::concurrency::thunk;
use crate::hir_codegen::exceptions::emit_post_call_unwind_check;
use crate::hir_codegen::read;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_common::abi::symbol;
use axle_hir::{HirCallTarget, HirExpr, HirExprKind, HirNodeId, HirType};
use inkwell::types::BasicTypeEnum;
use inkwell::types::StructType;
use inkwell::values::{BasicValueEnum, FunctionValue, IntValue, PointerValue};
use inkwell::AddressSpace;
use inkwell::AtomicOrdering;

/// What the thunk actually invokes. Plain function calls and
/// methods both route through `SpawnKind::Function` because the
/// receiver — when present — is already encoded as `args[0]` per
/// the method-call HIR contract; `spawn new Class(args)` needs an
/// allocate-then-ctor sequence that only `SpawnKind::Constructor`
/// carries enough information to emit.
pub(super) enum SpawnKind<'ctx> {
    /// Direct call to a top-level user function or class method.
    /// Methods carry the receiver as `args[0]` so the thunk's
    /// pack/unpack walk handles them with no extra plumbing.
    Function(FunctionValue<'ctx>),
    /// `spawn new Class(args)` — allocate the class struct inside
    /// the thunk via `@malloc`, zero it, call `Class::__ctor(self, args…)`,
    /// stamp the RTTI `__type_id` tag, then widen `self` (a pointer)
    /// to `i64` for the handle. `class_id` carries the `TypeId` so the
    /// thunk can stamp it without re-resolving from the ctor function.
    Constructor {
        ctor: FunctionValue<'ctx>,
        struct_ty: StructType<'ctx>,
        class_id: axle_hir::TypeId,
    },
    /// `spawn asyncFn(args)` — the spawned worker thread drives the coroutine
    /// to completion on its OWN event loop (thread-per-core). The inner async
    /// call was rewritten to `CoroCreate` by async-lowering; the thunk builds
    /// and registers the coroutine frame from the unpacked args (via
    /// `super::coro_create::build_coro_frame_and_register`) and drives it with
    /// `axle_coro_await`, whose already-widened `i64` result becomes the
    /// `Task<T>` handle value.
    AsyncCoroutine {
        resume: axle_hir::FunctionId,
        frame_type: axle_hir::TypeId,
    },
}

/// Layout plan for a spawn site. `arg_exprs` points at the original
/// HIR args; `arg_llvm_tys` mirrors their LLVM lowered types for
/// both the struct construction at the spawn site and the GEP-based
/// unpacking inside the thunk.
pub(super) struct SpawnArgsPlan<'a, 'ctx> {
    pub(super) arg_exprs: &'a [HirExpr],
    pub(super) arg_llvm_tys: Vec<BasicTypeEnum<'ctx>>,
}

pub(in crate::hir_codegen) fn spawn_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inner: &HirExpr,
    node_id: HirNodeId,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let SpawnTarget {
        kind,
        future_ty,
        args: args_plan,
    } = resolve_target(cg, inner)?;

    // Peel Task<T> / Future<T> → T once here so widen_value_to_i64
    // receives the unwrapped result type directly (CONV-001: codegen
    // reads a stored type, does not re-derive semantic decisions).
    let result_ty = match future_ty {
        HirType::Task(t) | HirType::Future(t) => *t,
        t => t,
    };

    // Evaluate arguments at the spawn site (not inside the thunk) so
    // they observe the caller's stack frame and local values.
    let evaluated_args = lower_spawn_args(cg, args_plan.arg_exprs)?;

    // Pack into a heap struct (or use null when no args).
    let (args_ptr, args_struct_size) = pack_args(cg, &args_plan.arg_llvm_tys, &evaluated_args)?;

    let thunk = thunk::build_thunk(cg, kind, result_ty, &args_plan, args_struct_size)?;

    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let spawn_fn_ty = i64_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false);
    let spawn_fn = cg.declare_runtime_fn(symbol::THREAD_SPAWN, spawn_fn_ty)?;

    // Release fence before the runtime call. The Rust-side
    // `axle_thread_spawn` creates an OS thread, and OS thread creation
    // is a synchronisation event that constitutes an implicit
    // Acquire on the child side. A Release here is sufficient to pin
    // the parent's pre-spawn writes visible to the child before it
    // starts — no Acquire is needed on the parent.
    // inkwell 0.9 swapped the second arg from a numeric SSID to a
    // `bool` (`is_single_thread`). Cross-thread fence == `false`.
    // `fence` is void-typed — giving it a name produces
    // `%name = fence ...` which the LLVM verifier rejects ("Instruction
    // has a name, but provides a void value!"). inkwell's
    // `build_fence` doesn't gate on this, so the empty label is
    // load-bearing.
    cg.ir().fence(AtomicOrdering::Release, false, "")?;
    let thunk_ptr = thunk.as_global_value().as_pointer_value();
    let site = cg.ir().call(
        spawn_fn,
        &[thunk_ptr.into(), args_ptr.into()],
        labels::LL_SPAWN_CALL,
    )?;
    let handle = cg.call_basic_value(site, "axle_thread_spawn must return an i64")?;
    // `axle_thread_spawn` raises `IllegalStateException` when the platform
    // refuses the thread, and a raise only arms the slot: without a poll
    // here it would fire at whatever call carries the next one — outside the
    // `try` that lexically holds the spawn, or at a `join()` that then
    // re-raises over it with "unknown handle". The spawn node carries no
    // cleanup stamp of its own, so the edge is bare.
    let cleanups = read::program::unwind_cleanups(cg, node_id);
    emit_post_call_unwind_check(cg, cleanups)?;
    Ok(handle)
}

/// What a `spawn` site resolved to: what the worker runs, what it hands back,
/// and the arguments it is handed.
///
/// The three travel together from the resolver to the thunk builder, so they
/// travel as one rather than as a positional triple whose middle element is a
/// type and whose others are not (CONV-014).
struct SpawnTarget<'a, 'ctx> {
    /// The callable the spawned thread enters.
    kind: SpawnKind<'ctx>,
    /// The spawn expression's own type — a `Task<T>` or `Future<T>` the
    /// caller peels to `T`.
    future_ty: HirType,
    /// The arguments, and the LLVM types the heap args struct lays out.
    args: SpawnArgsPlan<'a, 'ctx>,
}

/// Resolve what a `spawn <expr>` runs on the worker thread.
///
/// Four shapes reach codegen:
///
///   1. a call to a top-level function;
///   2. a call to a method — the receiver is `args[0]` per the method-call
///      HIR contract, so it is packed into the thunk's args struct beside the
///      user parameters with no special handling;
///   3. `new Class(args)`;
///   4. the `CoroCreate` async lowering rewrote an async call to.
///
/// Every other shape is a sema leak: E0710 through E0713 refuse them with a
/// span, so reaching the last arm means a check was bypassed — a typed
/// internal error is the honest report, not a guess at what the user meant.
fn resolve_target<'a, 'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    inner: &'a HirExpr,
) -> Result<SpawnTarget<'a, 'ctx>, CodegenError> {
    match &inner.kind {
        HirExprKind::Call(call) => Ok(SpawnTarget {
            kind: SpawnKind::Function(resolve_callee(cg, call)?),
            future_ty: inner.ty.clone(),
            args: SpawnArgsPlan {
                arg_exprs: &call.args,
                arg_llvm_tys: lower_arg_types(cg, &call.args)?,
            },
        }),

        HirExprKind::HeapAlloc(alloc) => {
            // E0712 refuses `spawn new T(...)` for a stdlib handle class.
            if cg.is_stdlib_handle(alloc.ty) {
                return Err(internal_err(msg::SPAWN_HANDLE_CLASS_CTOR_LEAKED_PAST_SEMA));
            }
            let ctor_fid = read::class::constructor(cg, alloc.ty)
                .ok_or_else(|| unsupported(msg::SPAWN_CLASS_NO_CTOR))?;
            Ok(SpawnTarget {
                kind: SpawnKind::Constructor {
                    ctor: cg.resolve_function(ctor_fid)?,
                    struct_ty: cg.resolve_struct_type(alloc.ty)?,
                    class_id: alloc.ty,
                },
                future_ty: inner.ty.clone(),
                args: SpawnArgsPlan {
                    arg_exprs: &alloc.args,
                    arg_llvm_tys: lower_arg_types(cg, &alloc.args)?,
                },
            })
        }

        // `spawn asyncFn(args)`: async lowering rewrote the inner call to a
        // `CoroCreate`, and the thunk drives it on the worker thread.
        HirExprKind::CoroCreate(cc) => Ok(SpawnTarget {
            kind: SpawnKind::AsyncCoroutine {
                resume: cc.resume,
                frame_type: cc.frame_type,
            },
            future_ty: inner.ty.clone(),
            args: SpawnArgsPlan {
                arg_exprs: &cc.args,
                arg_llvm_tys: lower_arg_types(cg, &cc.args)?,
            },
        }),

        _ => Err(internal_err(msg::SPAWN_NOT_DIRECT_CALL_LEAKED_PAST_SEMA)),
    }
}

/// The function a spawned direct call enters.
///
/// Each refusal names the sema check that should already have produced a
/// diagnostic with a span, so reaching one here reports a bypassed gate
/// rather than a shape the user can fix.
fn resolve_callee<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    call: &axle_hir::HirCallExpr,
) -> Result<inkwell::values::FunctionValue<'ctx>, CodegenError> {
    match call.target {
        HirCallTarget::Function(fid) => {
            // E0710 refuses spawning an `extern "C" fn`. The table read is
            // guarded like every other resolver here: the freeze makes the
            // index valid in practice, but a broken upstream invariant must
            // surface as a propagated error rather than an index panic, whose
            // unwind can cross the FFI edge.
            let is_native = read::function::definition(cg, fid)
                .map(|f| f.is_native)
                .ok_or_else(|| internal_err(msg::SPAWN_FN_ID_OUT_OF_RANGE))?;
            if is_native {
                return Err(internal_err(msg::SPAWN_NATIVE_FN_LEAKED_PAST_SEMA));
            }
            cg.resolve_function(fid)
        }

        // E0711 refuses spawning a stdlib handle class's method.
        HirCallTarget::Method { class, method } => {
            if cg.is_stdlib_handle(class) {
                return Err(internal_err(
                    msg::SPAWN_HANDLE_CLASS_METHOD_LEAKED_PAST_SEMA,
                ));
            }
            cg.resolve_method(class, method)
        }

        // E0713 refuses every other call-target shape. Enumerated rather than
        // wildcarded so a new target must be classified here.
        HirCallTarget::Constructor(_)
        | HirCallTarget::TraitMethod { .. }
        | HirCallTarget::Builtin(_)
        | HirCallTarget::VectorBuiltin { .. }
        | HirCallTarget::Indirect(_)
        | HirCallTarget::Import(_) => {
            Err(internal_err(msg::SPAWN_TARGET_NOT_DIRECT_LEAKED_PAST_SEMA))
        }
    }
}

fn lower_arg_types<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Vec<BasicTypeEnum<'ctx>>, CodegenError> {
    let mut out = Vec::with_capacity(args.len());
    for a in args {
        out.push(cg.mcg.type_mapper.map(&a.ty)?);
    }
    Ok(out)
}

/// Eagerly evaluate each argument expression. Values are produced
/// in the caller's context and packed into the heap struct before
/// the thread is spawned.
fn lower_spawn_args<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Vec<BasicValueEnum<'ctx>>, CodegenError> {
    let mut out = Vec::with_capacity(args.len());
    for a in args {
        out.push(cg.lower_expr(a)?);
    }
    Ok(out)
}

/// Allocate the heap args struct if there are any args, store each
/// arg into it, and return the pointer plus the struct size. Zero
/// args → `(null, 0)`.
fn pack_args<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arg_llvm_tys: &[BasicTypeEnum<'ctx>],
    evaluated: &[BasicValueEnum<'ctx>],
) -> Result<(PointerValue<'ctx>, IntValue<'ctx>), CodegenError> {
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let i64_ty = cg.context.i64_type();
    let layout = SpawnArgsLayout::from_arg_types(cg.context, arg_llvm_tys);
    if layout.is_empty() {
        return Ok((ptr_ty.const_null(), i64_ty.const_zero()));
    }

    let struct_ty = layout.struct_ty;
    let size_const = struct_ty
        .size_of()
        .ok_or_else(|| internal_err(msg::SPAWN_ARGS_NO_SIZE))?;

    // Thread the LLVM size_of expression through to the thunk's
    // `axle_spawn_args_free` by passing the IntValue directly. This preserves
    // the `ptrtoint (gep null, 1)` constant expression all the way
    // through codegen so LLVM resolves it during finalisation.
    // Extracting the constant eagerly (e.g. via
    // `get_zero_extended_constant()` + a rebuilt `i64.const_int`)
    // would yield `0` for any struct whose size_of had not yet folded,
    // and the thunk would `axle_spawn_args_free(ptr, 1)` and corrupt the
    // freelist.
    let ptr = alloc_raw_struct(cg, size_const, labels::LL_SPAWN_ARGS_ALLOC)?;

    for (i, value) in evaluated.iter().enumerate() {
        let field_ptr =
            cg.ir()
                .struct_gep(struct_ty, ptr, i as u32, &labels::ll_spawn_arg_ptr(i))?;
        cg.ir().store(field_ptr, *value)?;
    }

    Ok((ptr, size_const))
}
