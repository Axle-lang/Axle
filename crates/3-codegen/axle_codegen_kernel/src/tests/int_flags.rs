//! [`FnBuilder::int_add_flags`] — the no-wrap flags actually land on the
//! emitted `add`, and only the requested ones.
//!
//! The flags are invisible to any assertion that only checks the value: a
//! patch that silently did nothing would still produce a correct sum. So
//! every test here reads the **printed IR**, which is where `nsw` / `nuw`
//! exist at all.

use axle_common::IntBits;

use crate::builder::IntWrapFlags;
use crate::ir::Context;
use crate::widths::SignFill;

/// Build `fn f(i64 a) -> i64 { ret a + a }` with `flags` on the addition and
/// hand back the printed module. Two uses of the same parameter keep the
/// operands non-constant, so LLVM emits a real `add` instruction to flag.
fn add_param_to_itself(ctx: &Context, flags: IntWrapFlags) -> String {
    let (module, builder, f) = super::i64_fn_fixture(ctx);
    let fb = builder.ir();
    let a = f
        .param(0)
        .expect("the fixture declares one parameter")
        .as_int()
        .unwrap();
    let sum = fb
        .int_add_flags(a, a, flags, "sum")
        .expect("a well-formed add on a positioned builder");
    fb.ret(Some(sum.into())).expect("ret");
    assert_valid!(module);
    module.ir_text()
}

/// Both flags requested, both printed — in LLVM's canonical
/// `add nuw nsw` order. A patch that set only one flag prints only one.
#[test]
fn test_int_add_flags_nsw_nuw_carries_both_flags_on_the_add() {
    let ctx = Context::new();
    let ir = add_param_to_itself(&ctx, IntWrapFlags::NSW_NUW);
    assert!(
        ir.contains("add nuw nsw"),
        "NSW_NUW must print both flags on the add; got:\n{ir}"
    );
}

/// `nsw` alone must not drag `nuw` in: the two are independent claims, and
/// an unproven `nuw` on an induction that steps through `-1 → 0` poisons the
/// value the loop header branches on.
#[test]
fn test_int_add_flags_nsw_only_carries_nsw_without_nuw() {
    let ctx = Context::new();
    let ir = add_param_to_itself(&ctx, IntWrapFlags::NSW);
    assert!(
        ir.contains("add nsw"),
        "NSW must print nsw on the add; got:\n{ir}"
    );
    assert!(
        !ir.contains("nuw"),
        "NSW must not carry nuw — the unsigned claim was not made; got:\n{ir}"
    );
}

/// The mirror: `nuw` alone carries no `nsw`.
#[test]
fn test_int_add_flags_nuw_only_carries_nuw_without_nsw() {
    let ctx = Context::new();
    let ir = add_param_to_itself(&ctx, IntWrapFlags::NUW);
    assert!(
        ir.contains("add nuw"),
        "NUW must print nuw on the add; got:\n{ir}"
    );
    assert!(!ir.contains("nsw"), "NUW must not carry nsw; got:\n{ir}");
}

/// No flag requested, no flag emitted — the wrapping addition keeps its
/// defined-on-overflow semantics, which a spurious flag would turn into
/// poison.
#[test]
fn test_int_add_flags_wrapping_carries_no_flag() {
    let ctx = Context::new();
    let ir = add_param_to_itself(&ctx, IntWrapFlags::WRAPPING);
    assert!(
        !ir.contains("nsw") && !ir.contains("nuw"),
        "WRAPPING must leave the add unflagged; got:\n{ir}"
    );
}

/// Degenerate input: two constant operands. LLVM folds the addition, so no
/// instruction exists to annotate — the call must still succeed and return
/// the folded value rather than failing on the missing instruction.
#[test]
fn test_int_add_flags_constant_operands_fold_to_the_sum() {
    let ctx = Context::new();
    let (_module, builder, _f) = super::i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64_ty = ctx.types().int(IntBits::B64);

    let sum = fb
        .int_add_flags(
            i64_ty.const_bits(20, SignFill::Zeroed),
            i64_ty.const_bits(22, SignFill::Zeroed),
            IntWrapFlags::NSW_NUW,
            "folded",
        )
        .expect("a constant fold is not a failure");

    assert!(
        sum.instruction().is_none(),
        "two constant operands must fold, leaving no instruction to flag"
    );
    assert_eq!(
        sum.zero_extended(),
        Some(42),
        "the folded value must still be the sum"
    );
}
