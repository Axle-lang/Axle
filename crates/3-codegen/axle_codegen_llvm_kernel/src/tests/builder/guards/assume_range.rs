//! [`FnBuilder::assume_int_in_range`] — the compare an assumed range emits, and
//! the bounds it refuses to state.
//!
//! `module.verify()` accepts every one of the falsehoods this door exists to
//! prevent: `assume(v <= -1)` over a `u8` verifies, and tells the optimiser the
//! call is unreachable for every value below 128. So the printed predicate and
//! constant are the behaviour, and each refusal is asserted to leave the module
//! without an assume.

use axle_common::IntBits;

use crate::bounds::{IntBounds, RangeAssumeLabels};
use crate::calls::FnParams;
use crate::compare::Signedness;
use crate::ir::{Context, IrResult, Value};
use crate::module::get_or_declare_fn;
use crate::tests::i64_fn_fixture;

const LABELS: RangeAssumeLabels<'static> = RangeAssumeLabels {
    lower: "range.lo",
    upper: "range.hi",
};

/// Assume `[lo, hi]` over a fresh `bits`-wide parameter; the outcome and the
/// module's text.
fn assumed(bits: u32, lo: i128, hi: Option<i128>, reading: Signedness) -> (IrResult<()>, String) {
    let ctx = Context::new();
    let module = ctx.open_module("t");
    let builder = ctx.open_builder();
    let ty = ctx.types().int_of_width(bits).expect("a non-zero width");
    let f = module.declare_function("f", FnParams::new().and(ty).fn_type_void(ctx.types()), None);
    let assume = get_or_declare_fn(
        &module,
        "llvm.assume",
        FnParams::new()
            .and(ctx.types().bool())
            .fn_type_void(ctx.types()),
    )
    .expect("first declaration of llvm.assume");
    let fb = builder.ir();
    fb.position(fb.append_in(f, "entry"));
    let value = f.param(0).expect("the function takes one parameter");
    let outcome = IntBounds::new(lo, hi)
        .and_then(|bounds| fb.assume_int_in_range(assume, value, bounds, reading, &LABELS));
    fb.ret(None).expect("ret builds");
    (outcome, module.ir_text())
}

fn assume_calls(ir: &str) -> usize {
    ir.matches("call void @llvm.assume").count()
}

/// A bound at the window's own edge says nothing the type does not, and emits
/// nothing.
#[test]
fn test_unsigned_byte_full_window_emits_no_assume() {
    let (outcome, ir) = assumed(8, 0, Some(255), Signedness::Unsigned);
    outcome.expect("the full window is a legal range");
    assert_eq!(
        assume_calls(&ir),
        0,
        "[0, 255] over a u8 is the type:\n{ir}"
    );
    assert!(
        !ir.contains("icmp"),
        "no compare for a trivial bound:\n{ir}"
    );
}

/// The failure this door closes: `hi = 255` compared signed is `v <= -1`.
#[test]
fn test_unsigned_byte_upper_bound_uses_the_unsigned_predicate() {
    let (outcome, ir) = assumed(8, 1, Some(200), Signedness::Unsigned);
    outcome.expect("[1, 200] is a u8 range");
    assert!(
        ir.contains("icmp uge i8 %0, 1"),
        "lower bound, unsigned:\n{ir}"
    );
    assert!(
        ir.contains("icmp ule i8 %0, -56"),
        "200 is the byte 0xC8, compared unsigned:\n{ir}"
    );
    assert!(!ir.contains("icmp s"), "no signed predicate on a u8:\n{ir}");
    assert_eq!(assume_calls(&ir), 2, "{ir}");
}

#[test]
fn test_signed_byte_nonnegative_range_states_only_the_floor() {
    let (outcome, ir) = assumed(8, 0, Some(127), Signedness::Signed);
    outcome.expect("[0, 127] is an i8 range");
    assert!(ir.contains("icmp sge i8 %0, 0"), "{ir}");
    assert!(!ir.contains("icmp sle"), "127 is the i8 ceiling:\n{ir}");
    assert_eq!(assume_calls(&ir), 1, "{ir}");
}

/// `200` at `i8` truncates to `-56`: a different number, so it is refused.
#[test]
fn test_signed_byte_bound_above_its_ceiling_is_refused() {
    let (outcome, ir) = assumed(8, 0, Some(200), Signedness::Signed);
    let err = outcome.expect_err("200 is not an i8");
    assert!(
        format!("{err:?}").contains("200"),
        "the bound is named: {err:?}"
    );
    assert_eq!(assume_calls(&ir), 0, "a refusal emits nothing:\n{ir}");
    assert!(!ir.contains("icmp"), "{ir}");
}

#[test]
fn test_unsigned_word_bound_past_the_signed_midpoint_keeps_its_bits() {
    let (outcome, ir) = assumed(32, 0, Some(3_000_000_000), Signedness::Unsigned);
    outcome.expect("3e9 is a u32");
    assert!(
        ir.contains("icmp ule i32 %0, -1294967296"),
        "3e9 as the i32 bit pattern, compared unsigned:\n{ir}"
    );
    assert!(!ir.contains("icmp s"), "{ir}");
}

#[test]
fn test_signed_word_at_its_ceiling_states_only_the_floor() {
    let (outcome, ir) = assumed(64, 0, Some(i128::from(i64::MAX)), Signedness::Signed);
    outcome.expect("i64::MAX is an i64");
    assert!(ir.contains("icmp sge i64 %0, 0"), "{ir}");
    assert_eq!(assume_calls(&ir), 1, "the ceiling is the type:\n{ir}");
}

#[test]
fn test_unsigned_word_holds_a_bound_past_i64_max() {
    let (outcome, ir) = assumed(64, 1, Some(i128::from(u64::MAX)), Signedness::Unsigned);
    outcome.expect("u64::MAX is a u64");
    assert!(ir.contains("icmp uge i64 %0, 1"), "{ir}");
    assert_eq!(assume_calls(&ir), 1, "u64::MAX is the type:\n{ir}");
}

#[test]
fn test_open_upper_bound_states_only_the_floor() {
    let (outcome, ir) = assumed(32, 5, None, Signedness::Signed);
    outcome.expect("a lower bound alone is a legal range");
    assert!(ir.contains("icmp sge i32 %0, 5"), "{ir}");
    assert_eq!(assume_calls(&ir), 1, "{ir}");
}

#[test]
fn test_negative_lower_bound_is_refused_for_an_unsigned_value() {
    let (outcome, ir) = assumed(32, -1, Some(10), Signedness::Unsigned);
    assert!(outcome.is_err(), "-1 is not a u32");
    assert_eq!(assume_calls(&ir), 0, "{ir}");
}

#[test]
fn test_negative_lower_bound_is_kept_for_a_signed_value() {
    let (outcome, ir) = assumed(32, -4, Some(10), Signedness::Signed);
    outcome.expect("-4 is an i32");
    assert!(ir.contains("icmp sge i32 %0, -4"), "{ir}");
    assert!(ir.contains("icmp sle i32 %0, 10"), "{ir}");
}

#[test]
fn test_empty_range_is_refused() {
    let (outcome, ir) = assumed(32, 9, Some(3), Signedness::Signed);
    let err = outcome.expect_err("lo > hi is empty");
    assert!(format!("{err:?}").contains("lower bound"), "{err:?}");
    assert_eq!(
        assume_calls(&ir),
        0,
        "assume(false) is never emitted:\n{ir}"
    );
}

/// A constant the assumed bound excludes is a **contradicted proof**, not a
/// hypothesis: the compare folds to `false`, and emitting `llvm.assume(false)`
/// would license deleting every path through the call — the UB this door
/// exists to prevent. It is refused, and nothing is emitted.
#[test]
fn test_constant_value_outside_the_assumed_range_is_refused() {
    let ctx = Context::new();
    let module = ctx.open_module("t");
    let builder = ctx.open_builder();
    let ty = ctx.types().int(IntBits::B32);
    let f = module.declare_function("f", FnParams::new().fn_type_void(ctx.types()), None);
    let assume = get_or_declare_fn(
        &module,
        "llvm.assume",
        FnParams::new()
            .and(ctx.types().bool())
            .fn_type_void(ctx.types()),
    )
    .expect("first declaration of llvm.assume");
    let fb = builder.ir();
    fb.position(fb.append_in(f, "entry"));
    // The constant `100`, assumed to lie in `[200, 300]`: `100 >= 200` folds
    // to `false`.
    let value: Value = fb.const_exact(ty, 100).expect("i32 holds 100").into();
    let bounds = IntBounds::new(200, Some(300)).expect("[200, 300] is a non-empty range");
    let outcome = fb.assume_int_in_range(assume, value, bounds, Signedness::Signed, &LABELS);
    fb.ret(None).expect("ret builds");

    assert!(
        outcome.is_err(),
        "a constant outside the bound is contradicted, got {outcome:?}"
    );
    let ir = module.ir_text();
    assert_eq!(assume_calls(&ir), 0, "a refusal emits no assume:\n{ir}");
    assert!(!ir.contains("icmp"), "a refusal emits no compare:\n{ir}");
}

/// A boolean read unsigned is `[0, 1]`: the whole type, so nothing is stated.
/// Read signed it is `[-1, 0]`, and `1` is the pattern of `-1` — refused.
#[test]
fn test_boolean_window_is_the_type_unsigned_and_refuses_one_signed() {
    let (outcome, ir) = assumed(1, 0, Some(1), Signedness::Unsigned);
    outcome.expect("[0, 1] is an i1 range");
    assert_eq!(assume_calls(&ir), 0, "{ir}");

    let (outcome, ir) = assumed(1, 1, Some(1), Signedness::Unsigned);
    outcome.expect("[1, 1] is an i1 range");
    assert!(ir.contains("icmp uge i1 %0, true"), "{ir}");
    assert!(!ir.contains("icmp s"), "{ir}");

    let (outcome, _) = assumed(1, 0, Some(1), Signedness::Signed);
    assert!(outcome.is_err(), "1 is not a signed i1");
}

/// The constant door stops at 64 bits, so a wider value has no window to check
/// a bound against.
#[test]
fn test_wide_integer_is_refused() {
    let (outcome, ir) = assumed(128, 0, Some(10), Signedness::Signed);
    let err = outcome.expect_err("no window past 64 bits");
    assert!(format!("{err:?}").contains("i128"), "{err:?}");
    assert_eq!(assume_calls(&ir), 0, "{ir}");
}

#[test]
fn test_non_integer_value_is_refused() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let assume = get_or_declare_fn(
        &module,
        "llvm.assume",
        FnParams::new()
            .and(ctx.types().bool())
            .fn_type_void(ctx.types()),
    )
    .expect("first declaration of llvm.assume");
    let fb = builder.ir();
    let slot = fb
        .alloca_in_entry(ctx.types().int(IntBits::B64), "p")
        .expect("alloca");
    let pointer = Value::from(slot);
    let bounds = IntBounds::new(0, Some(1)).expect("[0, 1] is a non-empty range");
    let outcome = fb.assume_int_in_range(assume, pointer, bounds, Signedness::Signed, &LABELS);
    assert!(outcome.is_err(), "a pointer has no integer range");
    assert_eq!(assume_calls(&module.ir_text()), 0);
}
