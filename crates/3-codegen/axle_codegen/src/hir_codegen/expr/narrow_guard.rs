//! `narrowChecked<T>(x)` — the guard that refuses a value the target width
//! does not hold, and the trap it calls.
//!
//! Its own file because it is a *control-flow* shape, where the rest of
//! [`super::casts`] is a value conversion: up to two compares, a cold block
//! that calls and never returns, and the narrowed value on the path that
//! resumes. The guard skeleton is the kernel's; what stays here is which
//! bounds are missed and what the trap is told.

use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, FunctionValue, IntValue};

use axle_codegen_kernel::bounds::{GuardAbort, SplitLabels, WindowGuardLabels};
use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::compare::Signedness;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::widths::IntWindow;
use axle_common::abi::{narrow_trap, symbol};
use axle_hir::ScalarSignedness;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::labels;

/// The abort a checked narrowing calls: the trap, and the four words it takes.
///
/// Named rather than a pair, because the two travel together to one call and
/// nothing at the site would catch them arriving in the wrong order
/// (CONV-014).
struct NarrowTrap<'ctx> {
    /// `axle_panic_narrow`, declared in this module.
    panic_fn: FunctionValue<'ctx>,
    /// The refused value, the window it missed, and how to read them.
    words: CallArgs<'ctx>,
}

/// Emit `narrowChecked<T>(x)`: trap unless `x` is a value `T` holds, then convert.
///
/// The guard is up to two compares, one per bound the source can miss, and
/// which of them is needed is a question about the two **types** — a `u32`
/// source cannot be below a `u8`'s zero, an `i64` source can miss both ends
/// of an `i8`. Asking it here is reading type data to choose an instruction,
/// the same thing `match_int_width` does one function down; what codegen does
/// not decide is *whether* a check is wanted at all, which is the sema stamp
/// this arm is reached by.
///
/// Each bound gets its own guard rather than one `or` of two compares: the
/// abort block is cold and unreachable-terminated, so two of them cost two
/// branches on a path no correct execution takes, and each names which bound
/// was missed in the IR a reader lands on.
///
/// The compares are in the **source's** width, against the target's bounds
/// widened into it, and use the source's signedness predicates — a negative
/// `i32` must read as below `u8`'s zero, which an unsigned compare would
/// read as a very large value instead. That is the case the whole intrinsic
/// exists for.
pub(super) fn checked_narrow<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
    from: &axle_hir::HirType,
    to: &axle_hir::HirType,
    target_ty: BasicTypeEnum<'ctx>,
    signedness: ScalarSignedness,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let iv = downcast::expect_int(v, "CheckedIntNarrowing operand lowers to an integer")?;
    let target =
        downcast::expect_int_type(target_ty, "CheckedIntNarrowing target is an integer type")?;
    let (Some(src), Some(dst)) = (from.int_kind(), to.int_kind()) else {
        return Err(internal_err(msg::CHECKED_NARROWING_NON_INTEGER));
    };
    let (source, window) = (
        IntWindow::new(src.min(), src.max()),
        IntWindow::new(dst.min(), dst.max()),
    );
    // Sema emits this kind only where a check can fail, so a window that holds
    // every value of the source is its rule and the kernel's having drifted
    // apart. Asked here, before anything is emitted, rather than counted out
    // of the guard afterwards: the question is about the two types, the kernel
    // already answers it, and a second reading assembled from side effects is
    // one more thing that can disagree with the first.
    if window.holds_all_of(source) {
        return Err(internal_err(msg::CHECKED_NARROWING_CHECKS_NOTHING));
    }
    let trap = narrow_trap_args(cg, iv, signedness, dst)?;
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
    // The abort path is cold — a judgement about this program, which is why
    // the kernel hands the branches back rather than deciding it.
    for br in guard.branches {
        branch_weights::attach(cg.md(), br, BranchProfile::RuntimeErrorGuard)?;
    }
    cg.match_int_width(iv, target, signedness).map(Into::into)
}

/// Declare `axle_panic_narrow` and build the four words it is called with:
/// the refused value, the window it missed, and how to read them.
///
/// The reading word is the trap's ABI, not the guard's geometry — the runtime
/// takes it apart with the same [`narrow_trap`] constants — so it is built
/// here, beside the declaration, and the kernel's guard carries it as opaque
/// call arguments.
fn narrow_trap_args<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    iv: IntValue<'ctx>,
    signedness: ScalarSignedness,
    dst: axle_common::IntKind,
) -> Result<NarrowTrap<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    // The trap names the value it refused, so the operand is widened to the
    // trap's `i64` once and shared by both guards. Emitted here, before the
    // guard, because both abort blocks must be dominated by it — not to save
    // an instruction. Both are cold, so the widening is the one part of the
    // trap that sits on the path an execution actually takes.
    let value = cg.match_int_width(iv, i64_ty, signedness)?;
    let readings = narrow_trap::Readings::new(!signedness.is_signed(), !dst.is_signed());
    let words = CallArgs::new()
        .and(value)
        .and(cg.ir().const_exact(i64_ty, dst.min())?)
        .and(cg.ir().const_exact(i64_ty, dst.max())?)
        .and(cg.ir().const_exact(i64_ty, i128::from(readings.word()))?);
    let panic_fn = cg.declare_runtime(symbol::PANIC_NARROW)?;
    Ok(NarrowTrap { panic_fn, words })
}
