//! `spawn expr`, `Thread::run(f, args…)` and `Thread::create(f, args…)`
//! lowering — argument evaluation, packing into a heap struct, and the runtime
//! call that launches the work.
//!
//! The three share everything but the door ([`super::spawn_door`]), read off
//! the stamped `SpawnRuntime`, and the result's fate, read off the stamped
//! `SpawnResult`. Each argument's handover ([`super::handover`]) is
//! raised here and released in the worker.
//!
//! The worker-side entry lives in [`super::thunk`]; `resolve_target` builds
//! the [`SpawnKind`] and [`SpawnArgsPlan`] it consumes.

use axle_common::IntBits;
use axle_hir::{
    ArgHandover, FunctionId, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirSpawn, HirType,
    SpawnResult, TypeId,
};

use axle_codegen_kernel::ir::{Function, Int, Pointer, Value};
use axle_codegen_kernel::types::{Repr, StructRepr};

use super::handover::{self, HandedArg};
use super::spawn_door::{self as door, DoorRelease};
use super::thunk_cache::WalkedRelease;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::concurrency::raw_alloc::alloc_raw_struct;
use crate::hir_codegen::concurrency::spawn_args_layout::SpawnArgsLayout;
use crate::hir_codegen::concurrency::thunk::{self, ThunkPlan, ThunkResult};
use crate::hir_codegen::exceptions::emit_polled_unwind_check;
use crate::hir_codegen::runtime::call_builder::RuntimeCall;
use crate::hir_codegen::{read, ProgramCodegen};
use crate::labels;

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
    Function(Function<'ctx>),
    /// `spawn new Class(args)` — allocate the class struct inside the thunk,
    /// run the constructor, then widen `self` to `i64` for the handle.
    Constructor(ConstructorLaunch<'ctx>),
    /// `spawn asyncFn(args)` (a `CoroCreate` after async lowering) — the thunk
    /// builds the coroutine frame from the unpacked args and drives it on the
    /// task's own stack; its already-widened `i64` result is the handle value.
    AsyncCoroutine {
        resume: FunctionId,
        frame_type: TypeId,
    },
}

/// The pieces of a `spawn new Class(args)` the thunk allocates and constructs
/// with.
pub(super) struct ConstructorLaunch<'ctx> {
    pub(super) ctor: Function<'ctx>,
    /// Read for `may_throw`, which decides whether the thunk polls after the
    /// constructor.
    pub(super) ctor_fid: FunctionId,
    pub(super) struct_ty: StructRepr<'ctx>,
    /// Stamped as the RTTI tag without re-resolving it from the constructor.
    pub(super) class_id: TypeId,
}

/// Layout plan for a spawn site. `arg_exprs` points at the original
/// HIR args; `arg_llvm_tys` mirrors their LLVM lowered types for
/// both the struct construction at the spawn site and the GEP-based
/// unpacking inside the thunk; `handover` is each argument's stamped
/// handover, read on both sides.
pub(super) struct SpawnArgsPlan<'a, 'ctx> {
    pub(super) arg_exprs: &'a [HirExpr],
    pub(super) arg_llvm_tys: Vec<Repr<'ctx>>,
    pub(super) handover: Vec<&'a ArgHandover>,
}

impl<'a, 'ctx> SpawnArgsPlan<'a, 'ctx> {
    /// The plan for `arg_exprs`, the arguments `spawn` packs.
    fn of(
        cg: &ProgramCodegen<'ctx, '_>,
        spawn: &'a HirSpawn,
        arg_exprs: &'a [HirExpr],
    ) -> Result<Self, CodegenError> {
        Ok(Self {
            arg_exprs,
            arg_llvm_tys: lower_arg_types(cg, arg_exprs)?,
            handover: (0..arg_exprs.len())
                .map(|index| spawn.arg_handover(index))
                .collect(),
        })
    }

    /// Each argument with its handover, paired with the value it has on the
    /// side asking: the frame's evaluated argument, or the worker's unpacked one.
    pub(super) fn handed<'p>(&'p self, values: &[Value<'ctx>]) -> Vec<HandedArg<'p, 'ctx>> {
        self.handover
            .iter()
            .zip(values)
            .zip(self.arg_exprs.iter().zip(&self.arg_llvm_tys))
            .map(|((handover, value), (expr, repr))| HandedArg {
                handover,
                value: *value,
                ty: &expr.ty,
                repr: *repr,
            })
            .collect()
    }
}

/// Lower one spawn node: evaluate its arguments in the caller, raise what the
/// task co-owns, pack them, build the thunk, and launch it through the door
/// its stamped runtime names.
///
/// No fence precedes the launch. The argument block reaches another thread
/// only through the runtime's own publication — a peer takes a task from a
/// mutex-guarded queue, and an OS thread starts after the block is written —
/// and both order the stores before them; the entry's unbounded memory
/// summary keeps the compiler from sinking one past the call. The launch goes
/// through the runtime-call door because the entry may run the new task
/// before returning, which allocates in its own arena and may reallocate a
/// buffer this frame cached a load from.
///
/// The task and `Thread::run` doors raise `IllegalStateException` when the
/// platform refuses a stack, its fault handler or the thread, and a raise only
/// arms the slot: unpolled, it would fire at the next call, outside the `try`
/// holding the spawn. The poll replays the cleanups `drop_insertion` stamps on
/// the node (`axle_hir_facts::cfg::unwind` counts a spawn as raising).
/// `Thread::create` raises nothing; its poll stays so the three lower alike.
pub(in crate::hir_codegen) fn spawn_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    spawn: &HirSpawn,
) -> Result<Value<'ctx>, CodegenError> {
    let SpawnTarget {
        kind,
        target_ty,
        args: args_plan,
    } = resolve_target(cg, spawn)?;

    let result = match spawn.result {
        // An `async fn` target types as `Future<T>` and is driven to its `T`
        // inside the worker, so the slot carries the peeled `T` — the type
        // the consuming `await` narrows by.
        SpawnResult::Handed => ThunkResult::Handed(match target_ty {
            HirType::Future(t) => t.as_ref(),
            t => t,
        }),
        SpawnResult::Discarded(release) => ThunkResult::Discarded {
            release,
            walked: spawn.result_release.as_ref().map(|walked| WalkedRelease {
                release: walked.clone(),
                ty: target_ty.clone(),
            }),
        },
    };

    // Evaluate arguments at the spawn site (not inside the thunk) so
    // they observe the caller's stack frame and local values.
    let evaluated_args = lower_spawn_args(cg, args_plan.arg_exprs)?;
    handover::raise_co_owned(cg, &args_plan.handed(&evaluated_args))?;

    // Pack into a heap struct (or use null when no args).
    let (args_ptr, args_struct_size) = pack_args(cg, &args_plan.arg_llvm_tys, &evaluated_args)?;

    let thunk = thunk::build_thunk(
        cg,
        ThunkPlan {
            kind,
            result,
            args: &args_plan,
            args_struct_size,
        },
    )?;

    let entry = door::SpawnDoor::of(spawn.runtime);
    let release = match entry.release {
        DoorRelease::Unclaimed => Some(door::unclaimed_release_args(cg, spawn.unclaimed_release)?),
        DoorRelease::NotOwed => None,
    };
    let mut launch = RuntimeCall::new(cg, entry.symbol)
        .arg(thunk.address())
        .arg(args_ptr);
    if let Some((kind, result_dtor)) = release {
        launch = launch.arg(kind).arg(result_dtor);
    }
    let handle = launch.build_basic(entry.label)?;
    emit_polled_unwind_check(cg, spawn.unwind.replay())?;
    Ok(handle)
}

/// What a `spawn` site resolved to: what the worker runs, what it hands back,
/// and the arguments it is handed.
struct SpawnTarget<'a, 'ctx> {
    /// The callable the spawned task enters.
    kind: SpawnKind<'ctx>,
    /// The target call's own type: the entry's result, or a `Future<T>` when
    /// the target is an `async fn` the worker drives to its `T`.
    target_ty: &'a HirType,
    /// The arguments, and the LLVM types the heap args struct lays out.
    args: SpawnArgsPlan<'a, 'ctx>,
}

/// Resolve what a `spawn <expr>` runs on a task stack.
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
/// Every other shape is refused by E0710–E0713, so reaching the last arm is a
/// bypassed check, reported as a typed internal error.
fn resolve_target<'a, 'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    spawn: &'a HirSpawn,
) -> Result<SpawnTarget<'a, 'ctx>, CodegenError> {
    let inner: &'a HirExpr = &spawn.call;
    match &inner.kind {
        HirExprKind::Call(call) => Ok(SpawnTarget {
            kind: SpawnKind::Function(resolve_callee(cg, call)?),
            target_ty: &inner.ty,
            args: SpawnArgsPlan::of(cg, spawn, &call.args)?,
        }),

        HirExprKind::HeapAlloc(alloc) => {
            // E0712 refuses `spawn new T(...)` for a stdlib handle class.
            if cg.is_stdlib_handle(alloc.ty) {
                return Err(internal_err(msg::SPAWN_HANDLE_CLASS_CTOR_LEAKED_PAST_SEMA));
            }
            // The constructor sema resolved for this site, read off the node; a
            // class that declares none of its own falls back to the ancestor's.
            let ctor_fid = alloc
                .ctor_fid
                .or_else(|| read::class::constructor(cg, alloc.ty))
                .ok_or_else(|| internal_err(msg::SPAWN_CLASS_NO_CTOR_LEAKED_PAST_SEMA))?;
            Ok(SpawnTarget {
                kind: SpawnKind::Constructor(ConstructorLaunch {
                    ctor: cg.resolve_function(ctor_fid)?,
                    ctor_fid,
                    struct_ty: cg.resolve_struct_type(alloc.ty)?,
                    class_id: alloc.ty,
                }),
                target_ty: &inner.ty,
                args: SpawnArgsPlan::of(cg, spawn, &alloc.args)?,
            })
        }

        // `spawn asyncFn(args)`: async lowering rewrote the inner call to a
        // `CoroCreate`, and the thunk drives it on the task's stack.
        HirExprKind::CoroCreate(cc) => Ok(SpawnTarget {
            kind: SpawnKind::AsyncCoroutine {
                resume: cc.resume,
                frame_type: cc.frame_type,
            },
            target_ty: &inner.ty,
            args: SpawnArgsPlan::of(cg, spawn, &cc.args)?,
        }),

        // Named rather than wildcarded: a new form must be classified here.
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::Field(_)
        | HirExprKind::SafeField(_)
        | HirExprKind::Index(_)
        | HirExprKind::ArrayLen(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::EnumCtor { .. }
        | HirExprKind::SelfExpr
        | HirExprKind::ArithBinary(_)
        | HirExprKind::CmpBinary(_)
        | HirExprKind::LogicBinary(_)
        | HirExprKind::BitBinary(_)
        | HirExprKind::RangeBinary(_)
        | HirExprKind::StringConcat { .. }
        | HirExprKind::Unary(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::MallocArray(_)
        | HirExprKind::StructInit(_)
        | HirExprKind::ArrayInit(_)
        | HirExprKind::HeapArrayInit { .. }
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::ArrayConcat { .. }
        | HirExprKind::TupleInit(_)
        | HirExprKind::TupleAccess { .. }
        | HirExprKind::Block(_)
        | HirExprKind::Ternary(_)
        | HirExprKind::Match(_)
        | HirExprKind::MatchType(_)
        | HirExprKind::NullCoalesce(_)
        | HirExprKind::Assign(_)
        | HirExprKind::Compound(_)
        | HirExprKind::IncDec(_)
        | HirExprKind::Deref(_)
        | HirExprKind::AddrOf(_)
        | HirExprKind::RefcountInc { .. }
        | HirExprKind::RefcountDec { .. }
        | HirExprKind::ShareOwned(_)
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::Cast(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::Await(_)
        | HirExprKind::AwaitTimeout(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::AsyncBlock(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::JoinCreate(_)
        | HirExprKind::Lambda(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Prefetch(_)
        | HirExprKind::Error => Err(internal_err(msg::SPAWN_NOT_DIRECT_CALL_LEAKED_PAST_SEMA)),
    }
}

/// The function a spawned direct call enters.
///
/// Each refusal names the sema check that should already have fired.
fn resolve_callee<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    call: &HirCallExpr,
) -> Result<Function<'ctx>, CodegenError> {
    match call.target {
        HirCallTarget::Function(fid) => {
            // E0710 refuses spawning an `extern "C" fn`.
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

/// The LLVM type each argument lowers to, for the args struct's layout.
pub(super) fn lower_arg_types<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Vec<Repr<'ctx>>, CodegenError> {
    let mut out = Vec::with_capacity(args.len());
    for a in args {
        out.push(cg.mcg.type_mapper.map(&a.ty)?);
    }
    Ok(out)
}

/// Eagerly evaluate each argument expression. Values are produced
/// in the caller's context and packed into the heap struct before
/// the thread is spawned.
pub(super) fn lower_spawn_args<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Vec<Value<'ctx>>, CodegenError> {
    let mut out = Vec::with_capacity(args.len());
    for a in args {
        out.push(cg.lower_expr(a)?);
    }
    Ok(out)
}

/// Allocate the heap args struct if there are any args, store each
/// arg into it, and return the pointer plus the struct size. Zero
/// args → `(null, 0)`.
pub(super) fn pack_args<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arg_llvm_tys: &[Repr<'ctx>],
    evaluated: &[Value<'ctx>],
) -> Result<(Pointer<'ctx>, Int<'ctx>), CodegenError> {
    let ptr_ty = cg.pointer_type();
    let i64_ty = cg.types().int(IntBits::B64);
    let layout = SpawnArgsLayout::from_arg_types(cg.types(), arg_llvm_tys);
    if layout.is_empty() {
        return Ok((ptr_ty.const_null(), i64_ty.const_zero()));
    }

    let struct_ty = layout.struct_ty;
    let size_const = cg
        .ir()
        .type_size_i64(struct_ty, labels::LL_SPAWN_ARGS_SIZE)
        .map_err(|_| internal_err(msg::SPAWN_ARGS_NO_SIZE))?;

    // Thread the LLVM `size_of` expression to the thunk's `axle_spawn_args_free`
    // as an `Int`, keeping the `ptrtoint (gep null, 1)` constant so LLVM resolves
    // it at finalisation: extracting it eagerly yields `0` for a size that had
    // not folded, and the thunk would free with size 1 and corrupt the freelist.
    let ptr = alloc_raw_struct(cg, size_const, labels::LL_SPAWN_ARGS_ALLOC)?;

    for (i, value) in evaluated.iter().enumerate() {
        let field_ptr =
            cg.ir()
                .struct_gep(struct_ty, ptr, i as u32, &labels::ll_spawn_arg_ptr(i))?;
        cg.ir().store_at(field_ptr, *value)?;
    }

    Ok((ptr, size_const))
}
