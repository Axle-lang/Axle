//! The internal `i64 (*mut u8)` thunk that runs on the spawned task's own
//! stack or on the OS thread a `Thread` launch started. It unpacks args from
//! the heap struct and frees it, dispatches to the target (free function or
//! `new Class(...)` ctor sequence), settles the result by its stamped fate — a
//! handed-on result is widened to `i64` for the uniform handle ABI, a
//! discarded one is released in place ([`super::discard`]) and the slot
//! carries zero — then releases what the task co-owned or was handed
//! ([`super::handover`]).
//!
//! **Why this bypasses `ModuleCg::declare_function`**: a thunk is addressed
//! only by its `Function`, never a `FunctionId`, under a synthesised
//! `__axle_spawn_thunk_<n>` symbol captured into the spawn call site.
//! Declaring it there would push it into `mcg.functions` and shift the
//! `FunctionId` index pass 3 relies on; thunks stay outside it.
//!
//! **Why the return is not routed through `emit_function_exit`**: `EmitState`
//! (cleanup, try and arena stacks) belongs to the *outer* function holding
//! the `spawn`, and its synchronized cleanups would otherwise be emitted inside
//! a thunk running in an execution context of its own. The thunk owns no
//! cleanup frame, try-scope or arena, so a bare return is the right shape and
//! its own cleanup (freeing the args struct, releasing the arguments) is
//! written by hand here.

use axle_common::abi::symbol;
use axle_common::IntBits;
use axle_hir_core::ids::FunctionId;
use axle_hir_core::ty::HirType;

use axle_codegen_llvm_kernel::calls::{CallArgs, FnParams};
use axle_codegen_llvm_kernel::ir::{Function, Int, Value};
use axle_codegen_llvm_kernel::regions::{CondBranch, CondBranchLabels, SynthFn, SynthFnPlan};
use axle_codegen_llvm_kernel::{calls, downcast};

use super::args_block::ArgsBlock;
use super::thunk_key::{ResultFate, ThunkKey};
use super::{discard, handed_release};
use crate::concurrency::abi64_map::abi64_encoding_of;
use crate::concurrency::frame::coro_create;
use crate::concurrency::launch::args_plan::{ArgsShape, SpawnArgsPlan};
use crate::concurrency::launch::spawn::SpawnKind;
use crate::concurrency::raw_alloc::alloc_raw_struct;
use crate::error::{internal_err, msg, CodegenError};
use crate::exceptions::post_call_check;
use crate::labels;
use crate::runtime::returned;
use crate::ProgramCodegen;

/// What the thunk's target produced, before its fate is applied.
pub(super) enum ThunkValue<'ctx> {
    /// A direct call's or a constructor's own value.
    Native {
        /// `None` for a `void` target.
        value: Option<Value<'ctx>>,
        raise: TargetRaise,
    },
    /// A driven coroutine's result, already widened into the slot's `i64` by
    /// `axle_coro_await` — the same widening a `Future<T>` result rides.
    Widened(Int<'ctx>),
}

/// Whether an exception may be pending behind the target's value, which is then
/// undefined.
#[derive(Clone, Copy)]
pub(super) enum TargetRaise {
    Possible,
    RuledOut,
}

impl TargetRaise {
    /// The verdict sema stamped on `callee`.
    fn of(cg: &ProgramCodegen<'_, '_>, callee: FunctionId) -> Self {
        match cg.callee_may_throw(callee) {
            true => Self::Possible,
            false => Self::RuledOut,
        }
    }
}

/// The inputs of one worker thunk: what it enters, what it does with the value,
/// the arguments it unpacks and the size of the block they were packed in.
pub(super) struct ThunkPlan<'a, 'ctx> {
    pub(super) kind: SpawnKind<'ctx>,
    pub(super) result: ResultFate,
    pub(super) args: &'a SpawnArgsPlan<'a, 'ctx>,
    pub(super) args_struct_size: Int<'ctx>,
}

/// The `internal i64 (*mut u8)` function a launch of this shape runs: it
/// unpacks the args struct and frees it, executes the target (plain call,
/// constructor sequence or driven coroutine), settles the result by `result`,
/// releases what the task was handed, and returns the slot.
///
/// One body per shape ([`super::thunk_key`]): a launch whose key matches one
/// already built reuses it.
pub(super) fn build_thunk<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    plan: ThunkPlan<'_, 'ctx>,
) -> Result<Function<'ctx>, CodegenError> {
    let key = ThunkKey {
        target: plan.kind.thunk_target(),
        result: plan.result.clone(),
        args: ArgsShape::of(plan.args),
    };
    cg.shared_function(
        |module| &mut module.spawn_thunks,
        key,
        |cg| emit_thunk(cg, plan),
    )
}

/// [`build_thunk`]'s body, emitted once per shape.
fn emit_thunk<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    plan: ThunkPlan<'_, 'ctx>,
) -> Result<Function<'ctx>, CodegenError> {
    let ThunkPlan {
        kind,
        result,
        args: args_plan,
        args_struct_size,
    } = plan;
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
        msg::SPAWN_THUNK_ARGS_STRUCT_PARAM_IS_A_POINTER,
    )?;

    // Every argument is a value once loaded, so the block is released before the
    // target runs. A zero-arg launch passed null with `size == 0`, which
    // `axle_spawn_args_free` skips.
    let block = ArgsBlock {
        ptr: args_ptr,
        size: args_struct_size,
    };
    let unpacked = block.unpack(cg, &args_plan.arg_llvm_tys)?;
    block.free_detached(cg)?;

    let produced = match kind {
        SpawnKind::Machine(site) => {
            // Registered on THIS task's carrier, whose task table and reactor
            // are its own; the scheduler's teardown frees the frame.
            let target_args = unpacked
                .get(..args_plan.arg_exprs.len())
                .ok_or_else(|| internal_err(msg::SPAWN_THUNK_ARGS_SHORTER_THAN_TARGET))?;
            let fut = coro_create::start_coroutine(cg, site, target_args)?;
            let fut_handle = returned::narrow::<Int>(fut, symbol::CORO_CREATE)?;
            let await_fn = cg.declare_runtime(symbol::CORO_AWAIT)?;
            let awaited = cg.ir().call(
                await_fn,
                &CallArgs::new().and(fut_handle),
                labels::LL_SPAWN_MACHINE_AWAIT,
            )?;
            ThunkValue::Widened(returned::of_call(awaited, symbol::CORO_AWAIT)?)
        }
        SpawnKind::Function(launch) => {
            let mut call_args = CallArgs::with_capacity(unpacked.len());
            call_args.extend(target_abi_args(cg, args_plan, &unpacked)?);
            let site = cg
                .ir()
                .call(launch.entry, &call_args, labels::LL_SPAWN_BODY_CALL)?;
            ThunkValue::Native {
                value: downcast::call_site_basic(site),
                raise: TargetRaise::of(cg, launch.callee),
            }
        }
        SpawnKind::Constructor(launch) => {
            let abi_args = target_abi_args(cg, args_plan, &unpacked)?;
            ThunkValue::Native {
                value: Some(launch.emit(cg, &abi_args)?.into()),
                raise: TargetRaise::of(cg, launch.ctor_fid),
            }
        }
    };

    let slot = match result {
        ResultFate::Handed(result_ty) => match produced {
            ThunkValue::Native { value, raise } => match raise {
                TargetRaise::Possible => widen_behind_a_raise_check(cg, value, &result_ty)?,
                TargetRaise::RuledOut => widen_value_to_i64(cg, value, &result_ty)?,
            },
            ThunkValue::Widened(slot) => slot,
        },

        // Nothing narrows a discarded result, so the slot carries the
        // conventional zero a `void` target leaves there.
        ResultFate::Discarded(owed) => {
            if let Some(owed) = owed {
                discard::release_discarded(cg, produced, &owed)?;
            }
            i64_ty.const_zero()
        }
    };

    // The task's own references to its arguments end with the target.
    handed_release::release(cg, args_plan, &unpacked)?;

    cg.ir().ret(Some(slot.into()))?;

    Ok(synth.close(&cg.ir()))
}

/// [`widen_value_to_i64`] behind a target that may have raised. A result
/// whose [`Abi64Encoding`](axle_codegen_llvm_kernel::widths::Abi64Encoding) is
/// `Boxed` (a tuple, a static array, a non-handle `User`) is boxed via
/// `axle_spawn_args_alloc`, behind an exception poll: with a throw pending the
/// runtime discards the return value before the consumer can unbox it
/// (`axle_thread_await` and `try_consume` restash the exception and answer
/// `0`), so a box would be orphaned and the guard returns `0` instead. Every
/// other encoding goes straight through [`widen_value_to_i64`].
///
/// The projection decides, never the type's shape: a stdlib handle class is a
/// `User` whose value already *is* the `i64` handle, and boxing it would put an
/// address where the consumer reads the handle.
fn widen_behind_a_raise_check<'ctx, 'hir>(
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
    // A raising target returns an undefined value: the true edge skips the box.
    let has_exc = post_call_check::poll_raised(cg)?;
    let region = CondBranch::open(
        &cg.ir(),
        has_exc,
        CondBranchLabels {
            then: labels::LL_THUNK_COMPOSITE_THROW_BB,
            els: labels::LL_THUNK_COMPOSITE_BOX_BB,
            join: labels::LL_THUNK_COMPOSITE_MERGE_BB,
        },
    )?;

    let zero = i64_ty.const_zero();
    let region = region.otherwise(&cg.ir(), Some(zero.into()))?;

    // Boxing may append blocks, so the edge reaching the φ is wherever the
    // builder ends up.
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
        msg::SPAWN_THUNK_COMPOSITE_RETURN_PHI_IS_I64,
    )?)
}

/// The unpacked arguments as the target's ABI takes them.
///
/// A static `T[N]` is an aggregate in the argument block but a pointer to its
/// storage at a call, so the loaded value is spilled to a slot of the thunk's
/// own frame: the block is released before the target runs and cannot be the
/// storage the target reads.
fn target_abi_args<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    args_plan: &SpawnArgsPlan<'_, 'ctx>,
    unpacked: &[Value<'ctx>],
) -> Result<Vec<Value<'ctx>>, CodegenError> {
    args_plan
        .arg_exprs
        .iter()
        .zip(unpacked)
        .map(|(arg, value)| {
            if !arg.ty.is_static_array() {
                return Ok(*value);
            }
            let slot = cg.ir().slot_in_entry(value.repr(), labels::LL_ADDROF_TMP)?;
            cg.ir().store_at(slot, *value)?;
            Ok(slot.ptr().into())
        })
        .collect()
}

/// Convert what the thunk produced into an `i64` for the uniform handle ABI.
/// `result_ty` is `T`, already peeled from `Future<T>`; `value == None` is a
/// `void` target.
///
/// `abi64_map` decides the encoding and
/// [`FnBuilder::widen_to_abi64`](axle_codegen_llvm_kernel::ir::FnBuilder::widen_to_abi64)
/// performs it, so this side and `await_op::narrow_i64_to_hir_type` read the
/// same value. What stays here is the half the kernel does not own: a composite
/// too large for the slot is boxed through `axle_spawn_args_alloc`, and the
/// await side unboxes and frees it.
pub(crate) fn widen_value_to_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: Option<Value<'ctx>>,
    result_ty: &HirType,
) -> Result<Int<'ctx>, CodegenError> {
    // A `void` target has nothing to encode: the slot carries zero.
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

/// Box `value` in a `size_of(target_ty)` block from `axle_spawn_args_alloc` and
/// return the pointer widened to `i64`. The await side frees it with the same
/// size, keeping the freelist balanced.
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

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, TypeId};
    use axle_hir_core::ty::{ArraySize, HirType};
    use axle_hir_core::verdict::AbandonedBlockRelease;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::HirProgram;
    use axle_hir_exports::StdlibMetadata;

    use axle_codegen_llvm_kernel::calls::FnParams;
    use axle_codegen_llvm_kernel::ir::Context;
    use axle_codegen_llvm_kernel::types::Packing;

    use super::*;
    use crate::concurrency::launch::constructor_launch::ConstructorLaunch;
    use crate::CodegenOptions;

    /// A `ProgramCodegen` over an empty program, positioned in a `void` probe entry.
    fn probe_cg<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> ProgramCodegen<'ctx, 'hir> {
        let cg = ProgramCodegen::new_with_opts(
            context,
            "spawn_thunk_test",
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

    /// The message of an internal refusal; any other outcome fails the test.
    fn internal_message(err: Option<CodegenError>) -> String {
        match err {
            Some(CodegenError::Internal { message }) => message,
            other => panic!("expected an internal refusal, got {other:?}"),
        }
    }

    /// A void target leaves nothing to encode, so the slot takes zero whatever the
    /// declared result type would box: the check happens before the encoding.
    #[test]
    fn test_widen_value_to_i64_void_target_widens_a_composite_type_to_zero() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = probe_cg(&context, &hir);
        let tuple = HirType::Tuple(vec![HirType::I32, HirType::I64].into());

        let slot = widen_value_to_i64(&mut cg, None, &tuple)
            .expect("a void target must widen to the zero slot");

        assert_eq!(
            slot.zero_extended(),
            Some(0),
            "a void target's slot carries zero, not a box"
        );
    }

    /// A range value has no slot encoding, so the widen side refuses it rather than
    /// writing an address or a truncated value into the handle.
    #[test]
    fn test_widen_value_to_i64_refuses_a_type_with_no_slot_encoding() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = probe_cg(&context, &hir);
        let range = HirType::Range(Box::new(HirType::I32));
        let value: Value = cg
            .ir()
            .const_exact(cg.types().int(IntBits::B32), 1)
            .expect("an i32 constant must build")
            .into();

        let err = widen_value_to_i64(&mut cg, Some(value), &range).err();

        assert_eq!(
            internal_message(err),
            msg::spawn_widen_value_unmatched(&range),
            "a refused result type must name the type the slot cannot carry"
        );
    }

    /// A static array is an aggregate in the args block but a pointer at a call, so
    /// the target gets the address of a spill; a scalar passes through unchanged.
    #[test]
    fn test_target_abi_args_spills_a_static_array_and_passes_a_scalar_through() {
        let context = Context::new();
        let hir = HirProgram::default();
        let cg = probe_cg(&context, &hir);
        let exprs = [
            HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I64,
                HirExprKind::IntLiteral(7),
            ),
            HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::Array {
                    elem: Box::new(HirType::I32),
                    size: ArraySize::Static(4),
                },
                HirExprKind::NullLiteral,
            ),
        ];
        let plan = SpawnArgsPlan {
            arg_exprs: &exprs,
            arg_llvm_tys: Vec::new(),
            handover: Vec::new(),
            roots: Vec::new(),
        };
        let scalar: Value = cg
            .ir()
            .const_exact(cg.types().int(IntBits::B64), 7)
            .expect("an i64 constant must build")
            .into();
        let aggregate: Value = cg
            .ir()
            .const_exact(cg.types().int(IntBits::B64), 9)
            .expect("an i64 constant must build")
            .into();

        let args = target_abi_args(&cg, &plan, &[scalar, aggregate])
            .expect("the arguments must map to the target's ABI");

        assert_eq!(args.len(), 2, "one target argument per spawn argument");
        assert_eq!(
            args[0].as_int().and_then(|value| value.zero_extended()),
            Some(7),
            "a scalar reaches the target as the value the thunk loaded"
        );
        assert!(
            args[1].as_pointer().is_some(),
            "a static array reaches the target as the address of its spill"
        );
    }

    /// A `new` launched on a class the program does not declare is sema drift, and
    /// the constructor sequence refuses it before tagging an object of unknown class.
    #[test]
    fn test_constructor_launch_refuses_a_class_the_program_does_not_declare() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = probe_cg(&context, &hir);
        let class = cg.types().named_struct("Orphan");
        class.set_body(&[cg.types().int(IntBits::B32).into()], Packing::Padded);
        let ctor = cg.mcg.module.declare_function(
            "orphan_ctor",
            FnParams::new()
                .and(cg.pointer_type())
                .fn_type_void(context.types()),
            None,
        );
        let launch = ConstructorLaunch {
            ctor,
            ctor_fid: FunctionId::new(0),
            struct_ty: class,
            class_id: TypeId::new(9),
            abandoned: AbandonedBlockRelease::Withheld,
        };

        let err = launch.emit(&mut cg, &[]).err();

        assert_eq!(
            internal_message(err),
            msg::SPAWN_CTOR_CLASS_LOOKUP_MISS,
            "a constructor launch over an undeclared class must name the drift"
        );
    }
}
