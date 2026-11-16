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

use axle_hir::{
    ArgHandover, FunctionId, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirSpawn, HirType,
    SpawnResult, TypeId,
};

use axle_codegen_kernel::ir::{Function, Value};
use axle_codegen_kernel::types::{Repr, StructRepr};

use super::args_block::ArgsBlock;
use super::handover::{self, HandedArg};
use super::refused_launch::LaunchReclaims;
use super::spawn_door::{self as door, DoorRelease};
use super::thunk_cache::WalkedRelease;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::concurrency::thunk::{self, ThunkPlan, ThunkResult};
use crate::hir_codegen::exceptions::emit_polled_unwind_check;
use crate::hir_codegen::runtime::call_builder::RuntimeCall;
use crate::hir_codegen::{read, ProgramCodegen};

/// What the thunk actually invokes. Plain function calls and methods both route
/// through [`SpawnKind::Function`] because the receiver — when present — is
/// already encoded as `args[0]` per the method-call HIR contract; `spawn new
/// Class(args)` needs an allocate-then-ctor sequence that only
/// [`SpawnKind::Constructor`] carries enough information to emit.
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
/// task co-owns, pack them, build the thunk and the reclaim, and launch through
/// the door its stamped runtime names.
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
    let block = ArgsBlock::packed(cg, &args_plan.arg_llvm_tys, &evaluated_args)?;

    let thunk = thunk::build_thunk(
        cg,
        ThunkPlan {
            kind,
            result,
            args: &args_plan,
            args_struct_size: block.size,
        },
    )?;

    // What the door calls if it refuses: nothing else could give the block and
    // the handed arguments back once no worker will run.
    let reclaim = LaunchReclaims::address_for(cg, &args_plan, block)?;

    let entry = door::SpawnDoor::of(spawn.runtime);
    let release = match entry.release {
        DoorRelease::Unclaimed => Some(door::unclaimed_release_args(cg, spawn.unclaimed_release)?),
        DoorRelease::NotOwed => None,
    };
    let mut launch = RuntimeCall::new(cg, entry.symbol)
        .arg(thunk.address())
        .arg(block.ptr);
    if let Some((kind, result_dtor)) = release {
        launch = launch.arg(kind).arg(result_dtor);
    }
    let handle = launch.arg(reclaim).build_basic(entry.label)?;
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
            let ctor_fid = read::class::site_constructor(cg, alloc.ty, alloc.ctor_fid)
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

#[cfg(test)]
mod tests {
    use axle_common::IntBits;
    use axle_diagnostics::Span;
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::{
        ArgHandover, HirExpr, HirExprKind, HirNodeId, HirProgram, HirSpawn, HirType, SpawnRuntime,
    };

    use axle_codegen_kernel::calls::FnParams;
    use axle_codegen_kernel::ir::Context;

    use super::*;
    use crate::hir_codegen::CodegenOptions;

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

    /// Each argument's handover, value, type and LLVM shape stay together, in the
    /// argument's order: the frame and the worker read the same pairing.
    #[test]
    fn test_spawn_args_plan_handed_pairs_each_argument_with_its_handover_and_value() {
        let context = Context::new();
        let hir = HirProgram::default();
        let cg = probe_cg(&context, &hir);
        let exprs = [
            HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::IntLiteral(3),
            ),
            HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::String,
                HirExprKind::NullLiteral,
            ),
        ];
        let lent = ArgHandover::Lent;
        let abandoned = ArgHandover::Abandoned;
        let i32_repr: Repr = cg.types().int(IntBits::B32).into();
        let ptr_repr: Repr = cg.pointer_type().into();
        let plan = SpawnArgsPlan {
            arg_exprs: &exprs,
            arg_llvm_tys: vec![i32_repr, ptr_repr],
            handover: vec![&lent, &abandoned],
        };
        let scalar: Value = cg
            .ir()
            .const_exact(cg.types().int(IntBits::B32), 3)
            .expect("an i32 constant must build")
            .into();
        let pointer: Value = cg.pointer_type().const_null().into();
        let values = [scalar, pointer];

        let handed = plan.handed(&values);

        assert_eq!(handed.len(), 2, "one handed argument per spawn argument");
        assert!(
            matches!(handed[0].handover, ArgHandover::Lent),
            "the first argument keeps its own handover"
        );
        assert!(
            matches!(handed[1].handover, ArgHandover::Abandoned),
            "the second argument keeps its own handover, not the first's"
        );
        assert_eq!(
            handed[0]
                .value
                .as_int()
                .and_then(|value| value.zero_extended()),
            Some(3),
            "each argument is paired with its own value"
        );
        assert!(
            matches!(handed[1].ty, HirType::String),
            "each argument carries its own HIR type"
        );
        assert_eq!(
            handed[0].repr, i32_repr,
            "each argument carries its own LLVM shape"
        );
        assert_eq!(
            handed[1].repr, ptr_repr,
            "each argument carries its own LLVM shape"
        );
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
