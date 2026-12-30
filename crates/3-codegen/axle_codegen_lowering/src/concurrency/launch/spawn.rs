//! `spawn expr`, `Thread::run(f, args…)` and `Thread::create(f, args…)`
//! lowering — argument evaluation, packing into a heap struct, and the runtime
//! call that launches the work.
//!
//! The three share everything but the door ([`super::spawn_door`]), read off
//! the stamped `SpawnRuntime`, and the result's fate, read off the stamped
//! `SpawnResult`. Each argument's handover ([`super::handover`]) is
//! raised here and released in the worker.
//!
//! The worker-side entry lives in [`super::thunk`]; [`resolve_target`] builds
//! the [`SpawnKind`] and [`SpawnArgsPlan`] it consumes.

use axle_hir_core::ids::FunctionId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::SpawnResult;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirSpawn};

use axle_codegen_llvm_kernel::ir::{Function, Value};

use super::args_block::ArgsBlock;
use super::args_plan::SpawnArgsPlan;
use super::constructor_launch::ConstructorLaunch;
use super::handover;
use super::machine_launch;
use super::refused_launch;
use super::spawn_door::{DoorEntry, SpawnDoor, WorkerResult};
use super::thunk_key::{OwedRelease, ResultFate, ThunkTarget};
use crate::concurrency::frame::coro_create::MachineSite;
use crate::concurrency::frame::result_release::ReleaseWords;
use crate::concurrency::launch::thunk::{self, ThunkPlan};
use crate::error::{internal_err, msg, CodegenError};
use crate::exceptions::emit_polled_unwind_check;
use crate::runtime::call_builder::RuntimeCall;
use crate::{read, ProgramCodegen};

/// What the thunk actually invokes. Plain function calls and methods both route
/// through [`SpawnKind::Function`] because the receiver — when present — is
/// already encoded as `args[0]` per the method-call HIR contract; `spawn new
/// Class(args)` needs an allocate-then-ctor sequence that only
/// [`SpawnKind::Constructor`] carries enough information to emit.
pub(super) enum SpawnKind<'ctx> {
    /// Direct call to a top-level user function or class method.
    /// Methods carry the receiver as `args[0]` so the thunk's
    /// pack/unpack walk handles them with no extra plumbing.
    Function(DirectLaunch<'ctx>),
    /// `spawn new Class(args)` — allocate the class struct inside the thunk,
    /// run the constructor, then widen `self` to `i64` for the handle.
    Constructor(ConstructorLaunch<'ctx>),
    /// A spawned machine (a `CoroCreate` after machine lowering). On a stack, the
    /// thunk builds its frame from the unpacked args and drives it; on none, the
    /// launch builds the frame and the carriers resume it.
    Machine(MachineSite),
}

/// The function or method a spawned call enters.
pub(super) struct DirectLaunch<'ctx> {
    pub(super) entry: Function<'ctx>,
    /// Names the verdicts sema stamped on the callee.
    pub(super) callee: FunctionId,
}

impl<'ctx> SpawnKind<'ctx> {
    /// The part of this target a thunk body is a function of.
    pub(super) fn thunk_target(&self) -> ThunkTarget<'ctx> {
        match self {
            Self::Function(launch) => ThunkTarget::Function(launch.entry),
            Self::Constructor(launch) => ThunkTarget::Constructor(launch.ctor, launch.class_id),
            Self::Machine(site) => ThunkTarget::MachineOnAStack(*site),
        }
    }
}

/// Lower one spawn node: evaluate its arguments in the caller, raise what the
/// task co-owns, and launch through the door its stamped runtime names — with
/// a thunk and a packed block, or with the machine's own frame.
///
/// The arguments are evaluated here, not by the worker, so they observe the
/// caller's frame.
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
/// the node (`axle_sema_facts::cfg::unwind` counts a spawn as raising).
/// `Thread::create` raises nothing; its poll stays so the three lower alike.
pub(crate) fn spawn_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    spawn: &HirSpawn,
) -> Result<Value<'ctx>, CodegenError> {
    let target = resolve_target(cg, spawn)?;
    let door = SpawnDoor::of(spawn.runtime);

    let values = target.args.evaluate(cg)?;
    handover::raise_co_owned(cg, &target.args.handed(&values))?;
    let door_args = match door.entry {
        DoorEntry::Thunk(result) => thunk_door_args(cg, spawn, target, &values, result)?,
        DoorEntry::Machine => machine_launch::door_args(cg, spawn, target, &values)?,
    };

    let mut launch = RuntimeCall::new(cg, door.symbol);
    for arg in door_args {
        launch = launch.arg(arg);
    }
    let handle = launch.build_basic(door.label)?;
    emit_polled_unwind_check(cg, spawn.unwind.replay())?;
    Ok(handle)
}

/// What a door that runs on a stack takes: the thunk, the block it unpacks, the
/// release of an unclaimed value when the value reaches a handle, and the
/// reclaim it calls if it refuses.
fn thunk_door_args<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    spawn: &HirSpawn,
    target: SpawnTarget<'_, 'ctx>,
    values: &[Value<'ctx>],
    worker_result: WorkerResult,
) -> Result<Vec<Value<'ctx>>, CodegenError> {
    let result = target.result_fate(spawn);
    let SpawnTarget { kind, args, .. } = target;
    let block = ArgsBlock::packed(cg, &args.arg_llvm_tys, values)?;
    let thunk = thunk::build_thunk(
        cg,
        ThunkPlan {
            kind,
            result,
            args: &args,
            args_struct_size: block.size,
        },
    )?;

    let mut door_args: Vec<Value<'ctx>> = vec![thunk.address().into(), block.ptr.into()];
    match worker_result {
        WorkerResult::ReachesAHandle => {
            let unclaimed = ReleaseWords::of(cg, spawn.result.unclaimed())?;
            door_args.push(unclaimed.kind.into());
            door_args.push(unclaimed.destructor.into());
        }
        WorkerResult::StaysInTheWorker => {}
    }
    door_args.push(refused_launch::reclaim_address(cg, &args, block)?.into());
    Ok(door_args)
}

/// What a `spawn` site resolved to: what the worker runs, what it hands back,
/// and the arguments it is handed.
pub(super) struct SpawnTarget<'a, 'ctx> {
    /// The callable the spawned task enters.
    pub(super) kind: SpawnKind<'ctx>,
    /// The target call's own type: the entry's result, or a `Future<T>` when
    /// the target is a machine the worker drives to its `T`.
    target_ty: &'a HirType,
    /// The arguments, and the LLVM types the heap args struct lays out.
    pub(super) args: SpawnArgsPlan<'a, 'ctx>,
}

impl SpawnTarget<'_, '_> {
    /// What the thunk does with the target's value, as `spawn` is stamped.
    ///
    /// A machine target types as `Future<T>` and is driven to its `T` inside the
    /// worker, so the slot carries the `T`: the type the consuming `await`
    /// narrows by.
    fn result_fate(&self, spawn: &HirSpawn) -> ResultFate {
        match &spawn.result {
            SpawnResult::Handed { .. } => {
                ResultFate::Handed(self.target_ty.awaited_value().clone())
            }
            SpawnResult::Discarded(release) => {
                ResultFate::Discarded(release.clone().map(|release| OwedRelease {
                    release,
                    ty: self.target_ty.clone(),
                }))
            }
        }
    }
}

/// Resolve what a `spawn <expr>` runs.
///
/// Four shapes reach codegen:
///
///   1. a call to a top-level function;
///   2. a call to a method — the receiver is `args[0]` per the method-call
///      HIR contract, so it is packed into the thunk's args struct beside the
///      user parameters with no special handling;
///   3. `new Class(args)`;
///   4. the `CoroCreate` machine lowering rewrote a machine call to.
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
            if read::class::is_stdlib_handle(cg, alloc.ty) {
                return Err(internal_err(msg::SPAWN_HANDLE_CLASS_CTOR_LEAKED_PAST_SEMA));
            }
            let ctor_fid = read::class::site_constructor(cg, alloc.ty, alloc.ctor_fid)
                .ok_or_else(|| internal_err(msg::SPAWN_CLASS_NO_CTOR_LEAKED_PAST_SEMA))?;
            Ok(SpawnTarget {
                kind: SpawnKind::Constructor(ConstructorLaunch {
                    ctor: cg.resolve_function(ctor_fid)?,
                    ctor_fid,
                    struct_ty: cg.resolve_struct_type(alloc.ty)?,
                    class_id: alloc.ty,
                    abandoned: alloc.unwind.replay().abandoned,
                }),
                target_ty: &inner.ty,
                args: SpawnArgsPlan::of(cg, spawn, &alloc.args)?,
            })
        }

        // A spawned machine: machine lowering rewrote the inner call to a
        // `CoroCreate`, and the thunk drives it on the task's stack.
        HirExprKind::CoroCreate(cc) => Ok(SpawnTarget {
            kind: SpawnKind::Machine(MachineSite::of(cc)),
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
        | HirExprKind::NewArray(_)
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
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::JoinCreate(_)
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
) -> Result<DirectLaunch<'ctx>, CodegenError> {
    match call.target {
        HirCallTarget::Function(fid) => {
            // E0710 refuses spawning an `extern "C" fn`.
            let is_native = read::function::definition(cg, fid)
                .map(|f| f.is_native)
                .ok_or_else(|| internal_err(msg::SPAWN_FN_ID_OUT_OF_RANGE))?;
            if is_native {
                return Err(internal_err(msg::SPAWN_NATIVE_FN_LEAKED_PAST_SEMA));
            }
            Ok(DirectLaunch {
                entry: cg.resolve_function(fid)?,
                callee: fid,
            })
        }

        // E0711 refuses spawning a stdlib handle class's method.
        HirCallTarget::Method { class, method } => {
            if read::class::is_stdlib_handle(cg, class) {
                return Err(internal_err(
                    msg::SPAWN_HANDLE_CLASS_METHOD_LEAKED_PAST_SEMA,
                ));
            }
            let (entry, callee) = cg.resolve_method_with_id(class, method)?;
            Ok(DirectLaunch { entry, callee })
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

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::SpawnRuntime;

    use axle_hir::expr::{HirExpr, HirExprKind, HirSpawn};
    use axle_hir::program::HirProgram;
    use axle_hir_exports::StdlibMetadata;

    use axle_codegen_llvm_kernel::calls::FnParams;
    use axle_codegen_llvm_kernel::ir::Context;

    use super::*;
    use crate::CodegenOptions;

    /// A `ProgramCodegen` over an empty program, positioned in a `void` probe entry.
    fn probe_cg<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> ProgramCodegen<'ctx, 'hir> {
        let cg = ProgramCodegen::new_with_opts(
            context,
            "spawn_test",
            StdlibMetadata::empty(),
            hir,
            CodegenOptions::default(),
        )
        .expect("ProgramCodegen::new_with_opts must succeed for an empty HIR program");
        let probe = cg.mcg.module.declare_function(
            "probe",
            FnParams::new().fn_type_void(context.types()),
            None,
        );
        let entry = cg.ir().append_in(probe, "entry");
        cg.ir().position(entry);
        cg
    }

    /// A spawn operand that is not a call is a bypassed sema check (E0710–E0713 are
    /// the refusals that should have fired), so codegen names it as an internal error.
    #[test]
    fn test_resolve_target_refuses_every_spawn_operand_that_is_not_a_call() {
        let context = Context::new();
        let hir = HirProgram::default();
        let cg = probe_cg(&context, &hir);
        let operands = [
            HirExprKind::IntLiteral(1),
            HirExprKind::NullLiteral,
            HirExprKind::SelfExpr,
        ];

        for kind in operands {
            let operand = HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind);
            let spawn = HirSpawn::launch(Box::new(operand), SpawnRuntime::Task);

            match resolve_target(&cg, &spawn).err() {
                Some(CodegenError::Internal { message }) => assert_eq!(
                    message,
                    msg::SPAWN_NOT_DIRECT_CALL_LEAKED_PAST_SEMA,
                    "a non-call operand must name the sema check that should have refused it"
                ),
                other => panic!("expected an internal refusal, got {other:?}"),
            }
        }
    }
}
