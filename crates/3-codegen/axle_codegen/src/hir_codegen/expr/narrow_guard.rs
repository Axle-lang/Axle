//! `narrowChecked<T>(x)`: the guard that refuses a value the target width does
//! not hold, and the trap it calls.
//!
//! A *control-flow* shape, unlike the value conversions of [`super::casts`]: up
//! to two compares, a cold block that calls and never returns, and the narrowed
//! value on the resuming path. The kernel owns the guard skeleton; this module
//! owns which bounds are missed and what the trap is told.

use axle_common::abi::{narrow_trap, symbol};
use axle_common::IntBits;
use axle_hir::{HirType, ScalarSignedness};

use axle_codegen_llvm_kernel::bounds::{GuardAbort, SplitLabels, WindowGuardLabels};
use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::compare::Signedness;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Function, Int, Value};
use axle_codegen_llvm_kernel::widths::IntWindow;

use super::casts::Conversion;
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::labels;

/// The abort a checked narrowing calls: the trap and the four words it takes.
struct NarrowTrap<'ctx> {
    /// `axle_panic_narrow`, declared in this module.
    panic_fn: Function<'ctx>,
    /// The refused value, the window it missed, and how to read them.
    words: CallArgs<'ctx>,
}

/// The source and target source-level types of a checked narrowing.
#[derive(Clone, Copy)]
pub(super) struct NarrowTypes<'a> {
    pub(super) from: &'a HirType,
    pub(super) to: &'a HirType,
}

/// The integer being refused and the reading its source type gives it.
#[derive(Clone, Copy)]
struct NarrowOperand<'ctx> {
    value: Int<'ctx>,
    signedness: ScalarSignedness,
}

/// Emits `narrowChecked<T>(x)`: trap unless `x` is a value `T` holds, then
/// convert.
///
/// The guard is up to two compares, one per bound the source can miss, decided
/// by the two **types** (a `u32` cannot be below a `u8`'s zero, an `i64` can miss
/// both ends of an `i8`). *Whether* a check is wanted is the sema stamp this arm
/// is reached by.
///
/// Each bound gets its own guard rather than one `or`: the abort block is cold,
/// and each names which bound was missed in the IR.
///
/// The compares are in the **source's** width, against the target's bounds
/// widened into it, with the source's signedness: a negative `i32` must read as
/// below `u8`'s zero, which an unsigned compare would read as a very large
/// value, the case the intrinsic exists for.
pub(super) fn checked_narrow<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    conversion: Conversion<'ctx>,
    types: NarrowTypes<'_>,
) -> Result<Value<'ctx>, CodegenError> {
    let signedness = conversion.signedness;
    let iv = downcast::expect_int(
        conversion.value,
        "CheckedIntNarrowing operand lowers to an integer",
    )?;
    let target = downcast::expect_int_type(
        conversion.target,
        "CheckedIntNarrowing target is an integer type",
    )?;
    let (Some(src), Some(dst)) = (types.from.int_kind(), types.to.int_kind()) else {
        return Err(internal_err(msg::CHECKED_NARROWING_NON_INTEGER));
    };
    // A bounded target is a contract sema proves and never reaches here: the
    // check is into the integer kind's own window.
    if types.to.declared_window().is_some() {
        return Err(internal_err(msg::WINDOW_CHECK_REACHED_CODEGEN));
    }
    let (source, window) = (
        IntWindow::new(src.min(), src.max()),
        IntWindow::new(dst.min(), dst.max()),
    );
    // Sema emits this kind only where a check can fail, so a window holding every
    // source value means the two have drifted.
    if window.holds_all_of(source) {
        return Err(internal_err(msg::CHECKED_NARROWING_CHECKS_NOTHING));
    }
    let trap = narrow_trap_args(
        cg,
        NarrowOperand {
            value: iv,
            signedness,
        },
        dst,
    )?;
    let guard = cg.ir().guard_int_window(
        iv,
        source,
        window,
        Signedness::from_signed(signedness.is_signed()),
        WindowGuardLabels {
            low_compare: labels::LL_NARROW_LO_CMP,
            high_compare: labels::LL_NARROW_HI_CMP,
            split: SplitLabels {
                abort_block: labels::LL_NARROW_PANIC,
                ok_block: labels::LL_NARROW_OK,
            },
            abort_call: labels::LL_NARROW_CALL,
        },
        GuardAbort {
            panic_fn: trap.panic_fn,
            args: &trap.words,
        },
    )?;
    // Coldness is a judgement about this program, which is why the kernel hands
    // the branches back.
    for br in guard.branches {
        branch_weights::attach(cg.md(), br, BranchProfile::RuntimeErrorGuard)?;
    }
    cg.match_int_width(iv, target, signedness).map(Into::into)
}

/// Declares `axle_panic_narrow` and builds the four words it is called with: the
/// refused value, the window it missed, and how to read them.
///
/// The reading word is the trap's ABI, not the guard's geometry (the runtime
/// takes it apart with the same [`narrow_trap`] constants), so it is built here
/// beside the declaration and the kernel's guard carries it as opaque arguments.
fn narrow_trap_args<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operand: NarrowOperand<'ctx>,
    dst: axle_common::IntKind,
) -> Result<NarrowTrap<'ctx>, CodegenError> {
    let NarrowOperand {
        value: iv,
        signedness,
    } = operand;
    let i64_ty = cg.types().int(IntBits::B64);
    // Widened to the trap's `i64` once, before the guard, so both abort blocks
    // are dominated by it.
    let value = cg.match_int_width(iv, i64_ty, signedness)?;
    let readings = narrow_trap::Readings::new(
        trap_reading(Signedness::from_signed(signedness.is_signed())),
        trap_reading(Signedness::from_signed(dst.is_signed())),
    );
    let words = CallArgs::new()
        .and(value)
        .and(cg.ir().const_exact(i64_ty, dst.min())?)
        .and(cg.ir().const_exact(i64_ty, dst.max())?)
        .and(cg.ir().const_exact(i64_ty, i128::from(readings.word()))?);
    let panic_fn = cg.declare_runtime(symbol::PANIC_NARROW)?;
    Ok(NarrowTrap { panic_fn, words })
}

/// The trap word naming how one side of a narrowing is read.
fn trap_reading(signedness: Signedness) -> narrow_trap::Reading {
    match signedness {
        Signedness::Signed => narrow_trap::Reading::Signed,
        Signedness::Unsigned => narrow_trap::Reading::Unsigned,
    }
}
