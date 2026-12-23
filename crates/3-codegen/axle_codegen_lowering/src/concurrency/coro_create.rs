//! `CoroCreate` lowering — the machine call site.
//!
//! Calling a machine starts its work: allocate the coroutine frame
//! (`axle_spawn_args_alloc(sizeof %__MachineFrame$f)`), stamp
//! `__state = MACHINE_STATE_START` into word 0, move the evaluated
//! arguments into the parameter fields (1..=N — the frame layout is
//! sema's contract, codegen transcribes the indices), register
//! the resume function with `axle_coro_create`, which hands back the
//! `Future<T>` i64 handle, and run the first segment with `axle_coro_start`:
//! the body executes in the caller up to its first wait, so the handle only
//! collects the result.

use axle_common::abi::{symbol, MACHINE_STATE_START};
use axle_common::IntBits;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::verdict::LentArguments;

use axle_hir::expr::HirCoroCreate;

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::ir::{Int, Pointer, Value};
use axle_codegen_llvm_kernel::types::StructRepr;

use super::drop_table::{self, DropEntry};
use super::spawn_door;
use crate::concurrency::raw_alloc::alloc_raw_struct;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::runtime::call_builder::RuntimeCall;
use crate::{read, ProgramCodegen};

/// Lower a machine call site: evaluate the arguments, then build the frame.
///
/// Every argument is evaluated BEFORE the frame is allocated. An argument can
/// itself throw (any `may_throw` call plants an unwind branch), and a throw
/// between the allocation and `axle_coro_create` — where the runtime takes
/// ownership — would leak a frame that is never registered in the task table.
/// Evaluating first means such a throw unwinds with no frame yet allocated,
/// as `spawn.rs::lower_spawn_args` does for the same reason.
pub(crate) fn coro_create<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    cc: &HirCoroCreate,
) -> Result<Value<'ctx>, CodegenError> {
    let arg_values = cc
        .args
        .iter()
        .map(|arg| cg.lower_expr(arg))
        .collect::<Result<Vec<_>, CodegenError>>()?;
    start_coroutine(cg, MachineSite::of(cc), &arg_values)
}

/// The machine one creation site runs: what a frame is built from beside its
/// argument values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MachineSite {
    /// The state-machine.
    resume: FunctionId,
    /// The struct its frame is laid out as.
    frame_type: TypeId,
    /// Who releases the arguments the frame only borrows.
    lent_arguments: LentArguments,
}

impl MachineSite {
    /// The machine `cc` creates.
    pub(super) fn of(cc: &HirCoroCreate) -> Self {
        Self {
            resume: cc.resume,
            frame_type: cc.frame_type,
            lent_arguments: cc.lent_arguments,
        }
    }
}

/// A coroutine frame ready to be registered: the five arguments
/// `axle_coro_create` and `axle_coro_launch` both begin with.
pub(super) struct BuiltCoroFrame<'ctx> {
    /// The state-machine.
    pub(super) resume: Pointer<'ctx>,
    /// The heap block, its state word at the start state and its parameter
    /// fields filled.
    pub(super) base: Pointer<'ctx>,
    pub(super) size: Int<'ctx>,
    /// The descriptor of its owned slots, and their count.
    pub(super) drops: Pointer<'ctx>,
    pub(super) drop_count: Int<'ctx>,
}

/// Build, register and start a coroutine from **pre-evaluated** argument
/// values, returning the `Future<T>` i64 handle. Shared by the machine call site
/// ([`coro_create`]) and the spawn thunk ([`super::thunk`], args unpacked
/// on the task's own stack); either evaluates the args first, for the reason
/// [`coro_create`] gives.
pub(super) fn start_coroutine<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    site: MachineSite,
    arg_values: &[Value<'ctx>],
) -> Result<Value<'ctx>, CodegenError> {
    let frame = BuiltCoroFrame::build(cg, site, arg_values)?;

    // The coroutine's *result* is invisible to `drop_insertion`, which only
    // sees the frame: its release on a cancel that discards it unawaited is
    // sema's stamp, passed beside the descriptor.
    let hir_fn = read::function::definition(cg, site.resume)
        .ok_or_else(|| internal_err(msg::CORO_CREATE_NOT_LOWERED))?;
    let (result_kind, result_dtor) =
        spawn_door::unclaimed_release_args(cg, read::function::machine_result_drop(hir_fn))?;

    let create_fn = cg.declare_runtime(symbol::CORO_CREATE)?;
    let call = cg.ir().call(
        create_fn,
        &CallArgs::new()
            .and(frame.resume)
            .and(frame.base)
            .and(frame.size)
            .and(frame.drops)
            .and(frame.drop_count)
            .and(result_kind)
            .and(result_dtor),
        labels::LL_CORO_CREATE_CALL,
    )?;
    let handle = cg.call_basic_value(
        call,
        msg::runtime_basic_call_returned_void(symbol::CORO_CREATE),
    )?;
    RuntimeCall::new(cg, symbol::CORO_START)
        .arg(handle)
        .build(labels::LL_CORO_START_CALL)?;
    Ok(handle)
}

impl<'ctx> BuiltCoroFrame<'ctx> {
    /// Allocate the frame of the machine at `site` and move the evaluated
    /// arguments in.
    pub(super) fn build(
        cg: &mut ProgramCodegen<'ctx, '_>,
        site: MachineSite,
        arg_values: &[Value<'ctx>],
    ) -> Result<Self, CodegenError> {
        let MachineSite {
            resume,
            frame_type,
            lent_arguments,
        } = site;
        let frame_st = cg.resolve_struct_type(frame_type)?;
        let size = cg
            .ir()
            .type_size_i64(frame_st, labels::LL_CORO_FRAME_SIZE)
            .map_err(|_| internal_err(msg::CORO_FRAME_NO_SIZE))?;

        let i64_ty = cg.types().int(IntBits::B64);

        // Same sized 8-aligned heap pair as the spawn args struct; the
        // runtime's frame teardown frees it.
        let frame_ptr = alloc_raw_struct(cg, size, labels::LL_CORO_FRAME_ALLOC)?;

        // Word 0: __state = START. The pend / local fields are always
        // written before read by machine construction, so no memset.
        let state_gep = cg
            .ir()
            .struct_gep(frame_st, frame_ptr, 0, labels::LL_CORO_STATE_GEP)?;
        cg.ir().store_at(
            state_gep,
            cg.ir()
                .const_exact(i64_ty, i128::from(MACHINE_STATE_START))?,
        )?;

        let hir_fn = read::function::definition(cg, resume)
            .ok_or_else(|| internal_err(msg::CORO_CREATE_NOT_LOWERED))?;
        let entries = DropEntry::of_frame(
            read::function::frame_drops(hir_fn),
            read::function::frame_array_drops(hir_fn),
            lent_arguments,
        );
        null_owned_fields(cg, frame_st, frame_ptr, &entries)?;

        // Move the pre-evaluated args into the parameter fields (1..=N).
        for (i, value) in arg_values.iter().enumerate() {
            let idx = (i + 1) as u32;
            let gep = cg
                .ir()
                .struct_gep(frame_st, frame_ptr, idx, &labels::ll_field_gep(idx))?;
            cg.ir().store_at(gep, *value)?;
        }

        let (drops_ptr, drops_len) = drop_table::define(
            cg,
            &labels::ll_frame_drops(resume.0, lent_arguments),
            frame_st,
            &entries,
        )?;

        let resume_fn = cg
            .mcg
            .function(resume)
            .ok_or_else(|| internal_err(msg::CORO_CREATE_NOT_LOWERED))?;
        Ok(Self {
            resume: resume_fn.address(),
            base: frame_ptr,
            size,
            drops: drops_ptr,
            drop_count: drops_len,
        })
    }
}

/// Null every owned frame field, so the teardown's release is a no-op until the
/// body assigns one.
///
/// `frame_pool` recycles frames, so a stale pointer left here would be
/// double-freed, and a cancel before the assignment would release garbage.
/// Which fields are owned is sema's answer (`machine_lowering::release_nulling`,
/// which also nulls each at the body's own release).
fn null_owned_fields<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    frame_st: StructRepr<'ctx>,
    frame_ptr: Pointer<'ctx>,
    entries: &[DropEntry<'_>],
) -> Result<(), CodegenError> {
    let null_ptr = cg.pointer_type().const_null();
    for entry in entries {
        let gep = cg.ir().struct_gep(
            frame_st,
            frame_ptr,
            entry.field,
            &labels::ll_field_gep(entry.field),
        )?;
        cg.ir().store_at(gep, null_ptr)?;
    }
    Ok(())
}
