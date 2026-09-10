//! [`FnBuilder::mulhi_signed`] — the high half of a 128-bit signed product.
//!
//! Every magic-multiply division lowering (constant divisor and
//! loop-invariant divisor alike) reduces to this one sequence, so a sign
//! error here is a wrong quotient in compiled code, not a build failure.
//! The trap is the shift: `ashr 64` and `lshr 64` on the 128-bit product
//! agree for non-negative operands and disagree for every negative one, and
//! both emit, link, and verify. The tests therefore check the *value*
//! against an `i128` reference computed in Rust — with negative operands —
//! rather than the shape of the emitted sequence.
//!
//! LLVM's IR builder constant-folds an instruction whose operands are all
//! constants, which is what lets a value check run without executing
//! anything: the folded `i64` is read straight back off the returned value.

use inkwell::context::Context;

use super::i64_fn_fixture;
use crate::ir::{FnBuilder, IrError};

/// `mulhiₛ(l, m)` computed independently, in Rust, at 128 bits.
fn mulhi_reference(l: i64, m: i64) -> i64 {
    (((l as i128) * (m as i128)) >> 64) as i64
}

/// The pairs that separate an arithmetic shift from a logical one, plus the
/// signed extremes the magic-division constants actually reach.
const CASES: &[(i64, i64)] = &[
    (0, 0),
    (7, 3),
    (1 << 62, 4),
    (-1, 1),
    (1, -1),
    (-1, -1),
    (-(1 << 62), 4),
    (i64::MIN, -1),
    (i64::MIN, i64::MIN),
    (i64::MAX, i64::MAX),
    (i64::MIN, i64::MAX),
    // A real signed magic pair: the multiplier for a divide-by-3.
    (0x5555_5555_5555_5556_u64 as i64, -1_000_003),
];

#[test]
fn test_mulhi_signed_matches_the_i128_reference_for_signed_operands() {
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    for &(l, m) in CASES {
        let hi = fb
            .mulhi_signed(
                i64t.const_int(l as u64, false),
                i64t.const_int(m as u64, false),
                "hi",
            )
            .expect("i64 operands are in the guarded domain");

        assert!(
            hi.is_const(),
            "constant operands must fold, so the value can be read back ({l}, {m})"
        );
        assert_eq!(
            hi.get_sign_extended_constant(),
            Some(mulhi_reference(l, m)),
            "mulhi_signed({l}, {m}) must equal the i128 reference — a logical \
             shift instead of an arithmetic one agrees on the non-negative \
             cases and is wrong here"
        );
    }
}

/// The one property no constant-folded check can be fooled about: with a
/// *runtime* operand the emitted sequence must sign-extend and shift
/// arithmetically. `lshr` here is the silent wrong-quotient bug.
#[test]
fn test_mulhi_signed_emits_a_sign_extending_sequence() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);
    let x = f
        .get_nth_param(0)
        .expect("f takes one i64")
        .into_int_value();

    let hi = fb
        .mulhi_signed(x, i64t.const_int(3, false), "hi")
        .expect("i64 operands are in the guarded domain");
    fb.ret(Some(&hi)).expect("terminate");

    let ir = module.print_to_string().to_string();
    assert!(ir.contains("sext i64"), "operands widen signed; got:\n{ir}");
    assert!(
        ir.contains("ashr i128") || ir.contains("ashr exact i128"),
        "the high half is taken with an ARITHMETIC shift; got:\n{ir}"
    );
    assert!(
        !ir.contains("lshr"),
        "a logical shift silently breaks every negative operand; got:\n{ir}"
    );
    assert!(
        ir.contains("trunc i128"),
        "the result narrows back to i64; got:\n{ir}"
    );
    assert_valid!(module);
}

/// A narrower operand is refused rather than widened behind the caller's
/// back: the magic constants are 64-bit and the sequence's whole correctness
/// argument rests on the product being exactly 128 bits wide.
#[test]
fn test_mulhi_signed_narrow_operand_is_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let i32t = ctx.i32_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let both_narrow = fb.mulhi_signed(i32t.const_zero(), i32t.const_zero(), "a");
    let left_narrow = fb.mulhi_signed(i32t.const_zero(), i64t.const_zero(), "b");
    let right_narrow = fb.mulhi_signed(i64t.const_zero(), i32t.const_zero(), "c");

    for r in [both_narrow, left_narrow, right_narrow] {
        assert!(
            matches!(r, Err(IrError::Shape { invariant: m, .. })
                if m.contains("mulhi_signed requires i64 operands")),
            "a non-i64 operand must be a Shape error, got {r:?}"
        );
    }
}
