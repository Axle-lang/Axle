//! [`FnBuilder::guard_int_window`] — which bounds a narrowing can miss, and
//! which predicate decides it.
//!
//! Two decisions, and neither is visible in a program's exit code. *Which*
//! bounds are compared comes from the two windows: a `u32` source cannot be
//! below a `u8`'s zero, so emitting a low compare there costs a branch that
//! is never taken, and *omitting* one an `i32` source needs lets a negative
//! through. *How* they are compared comes from the source's reading: a
//! negative `i32` must compare **below** a `u8`'s zero, and an unsigned
//! predicate reads the same bits as a very large value — which passes the low
//! bound and fails the high one, so the trap still fires and the exit code
//! still says 1. The wrong bound is named on stderr and nothing else moves.
//!
//! So the predicates are asserted in the IR, at the four corners of the
//! source/target signedness square. The corpus reaches only the signed-source
//! half (every `narrowChecked` sample narrows from an `i32`), which is why
//! the unsigned half is pinned here rather than left to a program to notice.

use inkwell::context::Context;

use axle_common::IntKind;

use super::i64_fn_fixture;
use crate::bounds::{GuardAbort, SplitLabels, WindowGuardLabels};
use crate::calls::CallArgs;
use crate::compare::Signedness;
use crate::ir::FnBuilder;
use crate::widths::IntWindow;

/// The names every guard below emits under.
const LABELS: WindowGuardLabels<'static> = WindowGuardLabels {
    low_compare: "narrow.lo",
    high_compare: "narrow.hi",
    split: SplitLabels {
        abort_block: "narrow.panic",
        ok_block: "narrow.ok",
    },
    abort_call: "narrow.call",
};

/// Every value of `kind`, as the guard's window.
fn window(kind: IntKind) -> IntWindow {
    IntWindow::new(kind.min(), kind.max())
}

/// Emit `guard_int_window` for `src → dst` over a fresh function and return
/// the module's IR text. The operand is the function's own parameter, so
/// nothing folds and every compare the guard wanted is in the output.
fn guarded_ir(src: IntKind, dst: IntKind) -> String {
    let ctx = Context::create();
    let (module, b, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &b);
    let value = f
        .get_first_param()
        .expect("the fixture declares one parameter")
        .into_int_value();
    let abort = module.add_function("trap", ctx.void_type().fn_type(&[], false), None);
    fb.guard_int_window(
        value,
        window(src),
        window(dst),
        Signedness::from_signed(src.is_signed()),
        LABELS,
        GuardAbort {
            panic_fn: abort,
            args: &CallArgs::new(),
        },
    )
    .expect("the entry block is open and inside a function");
    // The ok path is where the builder is left, and an open block is not
    // valid IR — terminate it so `print_to_string` is read off a module that
    // would also verify.
    fb.ret(Some(&value)).expect("the ok block is open");
    module.print_to_string().to_string()
}

/// The compare instruction naming `label`, if the guard emitted one.
fn compare_line(ir: &str, label: &str) -> Option<String> {
    ir.lines()
        .find(|l| l.contains(&format!("%{label} = icmp")))
        .map(|l| l.trim().to_string())
}

/// `i32 → i8`: the source misses both ends, and both compares are signed.
/// A `sgt` on the high bound is what refuses `300`; a `ugt` would read the
/// same operand unsigned and refuse a *different* set.
#[test]
fn test_guard_int_window_signed_source_missing_both_ends_compares_signed() {
    let ir = guarded_ir(IntKind::I32, IntKind::I8);
    let lo = compare_line(&ir, "narrow.lo").expect("an i32 can be below i8::MIN");
    let hi = compare_line(&ir, "narrow.hi").expect("an i32 can be above i8::MAX");
    assert!(lo.contains("icmp slt"), "{lo}");
    assert!(lo.contains("-128"), "{lo}");
    assert!(hi.contains("icmp sgt"), "{hi}");
    assert!(hi.contains("127"), "{hi}");
}

/// `i32 → u8`: the case the intrinsic exists for. The low bound is `0` and
/// the compare must be **signed** — `-1 ult 0` is false, so an unsigned
/// predicate here lets every negative operand through the bound that was
/// added to stop it.
#[test]
fn test_guard_int_window_signed_source_into_unsigned_target_compares_signed_at_zero() {
    let ir = guarded_ir(IntKind::I32, IntKind::U8);
    let lo = compare_line(&ir, "narrow.lo").expect("an i32 can be below zero");
    assert!(lo.contains("icmp slt"), "{lo}");
    assert!(lo.contains(" 0"), "{lo}");
}

/// `u32 → u8`: an unsigned source has no low bound to miss — `u8`'s floor is
/// `u32`'s floor — so no low compare is emitted, and the one that is uses the
/// unsigned predicate.
#[test]
fn test_guard_int_window_unsigned_source_emits_only_the_high_bound_unsigned() {
    let ir = guarded_ir(IntKind::U32, IntKind::U8);
    assert!(
        compare_line(&ir, "narrow.lo").is_none(),
        "a u32 cannot be below a u8's zero:\n{ir}"
    );
    let hi = compare_line(&ir, "narrow.hi").expect("a u32 can be above u8::MAX");
    assert!(hi.contains("icmp ugt"), "{hi}");
    assert!(hi.contains("255"), "{hi}");
}

/// `u32 → i32`: same width, and the only value that misses is one above
/// `i32::MAX`. Read signed that operand is negative and passes every signed
/// predicate, so the compare must be `ugt` against `2147483647`.
#[test]
fn test_guard_int_window_unsigned_source_into_signed_target_of_equal_width() {
    let ir = guarded_ir(IntKind::U32, IntKind::I32);
    assert!(
        compare_line(&ir, "narrow.lo").is_none(),
        "a u32 cannot be below an i32's floor:\n{ir}"
    );
    let hi = compare_line(&ir, "narrow.hi").expect("a u32 can be above i32::MAX");
    assert!(hi.contains("icmp ugt"), "{hi}");
    assert!(hi.contains("2147483647"), "{hi}");
}

/// `i32 → u32`: the mirror. Only the floor can be missed, and only a signed
/// compare sees it.
#[test]
fn test_guard_int_window_signed_source_into_unsigned_target_of_equal_width() {
    let ir = guarded_ir(IntKind::I32, IntKind::U32);
    let lo = compare_line(&ir, "narrow.lo").expect("an i32 can be below zero");
    assert!(lo.contains("icmp slt"), "{lo}");
    assert!(
        compare_line(&ir, "narrow.hi").is_none(),
        "an i32 cannot exceed a u32's ceiling:\n{ir}"
    );
}

/// `u8 → i16`: the target holds every value of the source. The guard emits
/// nothing, and [`IntWindow::holds_all_of`] is the reading its caller uses to
/// decline before reaching here — asserted together so the two cannot drift.
#[test]
fn test_guard_int_window_target_holding_the_whole_source_emits_no_compare() {
    assert!(window(IntKind::I16).holds_all_of(window(IntKind::U8)));
    let ir = guarded_ir(IntKind::U8, IntKind::I16);
    assert!(compare_line(&ir, "narrow.lo").is_none(), "{ir}");
    assert!(compare_line(&ir, "narrow.hi").is_none(), "{ir}");
}
