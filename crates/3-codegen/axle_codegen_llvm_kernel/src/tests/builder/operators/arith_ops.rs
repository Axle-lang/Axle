//! The arithmetic / cast surface of `builder/operators/arith.rs`, attacked at the
//! points where a wrapper can be wrong without producing invalid IR.
//!
//! Every op in this family is a thin pass-through to inkwell, which is
//! exactly why `assert_valid!` alone certifies nothing here: `int_signed_div`
//! forwarding to `build_int_unsigned_div` emits perfectly valid IR that
//! computes the wrong quotient for a negative dividend. The signedness pairs
//! (`sdiv`/`udiv`, `srem`/`urem`, `ashr`/`lshr`, `sitofp`/`uitofp`) are
//! therefore pinned on the **emitted opcode**, one occurrence each, so a
//! swapped or copy-pasted forwarding reddens.
//!
//! The width sweeps run the mission's boundary set — 1, 7, 8, 63, 64, 65,
//! 127, 128 — because a guard spelled `< 64` and a guard spelled `!= 64`
//! agree on every width below the slot and disagree above it, and only the
//! above-the-slot cases tell them apart.

use axle_common::IntBits;

use crate::builder::{FloatCmp, Signedness};
use crate::ir::{Context, IrError};
use crate::tests::i64_fn_fixture;
use crate::types::{FloatBits, IntRepr};
use crate::widths::SignFill;

/// How many times `needle` occurs in the printed module. Occurrence *counts*
/// rather than `contains`: an op emitted twice and its sibling not at all
/// still satisfies a `contains` pair.
pub(in crate::tests) fn occurrences(ir: &str, needle: &str) -> usize {
    ir.matches(needle).count()
}

/// The LLVM integer type of an arbitrary width, for the boundary sweeps.
pub(in crate::tests) fn int_of_width(ctx: &Context, bits: u32) -> IntRepr<'_> {
    ctx.types()
        .int_of_width(bits)
        .expect("LLVM carries integers far wider than the sweep's ceiling")
}

/// `sdiv` / `udiv` / `srem` / `urem` are four different machine instructions
/// selected by two booleans a wrapper can invert silently. Each must appear
/// exactly once: the operand is a parameter, so nothing folds and the count
/// is the wrapper's own doing.
#[test]
fn test_int_div_and_rem_emit_the_opcode_their_signedness_names() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let p = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();
    let d = i64t.const_bits(7, SignFill::Zeroed);
    let sd = fb.int_signed_div(p, d, "a").expect("sdiv builds");
    let ud = fb.int_unsigned_div(p, d, "b").expect("udiv builds");
    let sr = fb.int_signed_rem(p, d, "c").expect("srem builds");
    let ur = fb.int_unsigned_rem(p, d, "d").expect("urem builds");
    let q = fb.int_add(sd, ud, "e").expect("add builds");
    let r = fb.int_add(sr, ur, "g").expect("add builds");
    let out = fb.int_add(q, r, "out").expect("add builds");
    fb.ret(Some(out.into())).expect("ret builds");

    let ir = module.ir_text();
    for op in ["sdiv", "udiv", "srem", "urem"] {
        assert_eq!(
            occurrences(&ir, op),
            1,
            "`{op}` must be emitted exactly once — a forwarding that lost its \
             signedness produces valid IR with the wrong result:\n{ir}"
        );
    }
    assert_valid!(module);
}

/// `sign_extend` picks between two instructions, not between two spellings:
/// `lshr` on a negative value yields a large positive one. The flag is a bare
/// positional `bool`, the shape most easily inverted at a call site.
#[test]
fn test_right_shift_sign_extend_flag_selects_ashr_over_lshr() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let p = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();
    let three = i64t.const_bits(3, SignFill::Zeroed);
    // Names are single letters so the SSA names cannot themselves contain the
    // opcode text the assertions count.
    let arith = fb
        .right_shift(p, three, Signedness::Signed, "a")
        .expect("ashr builds");
    let logical = fb
        .right_shift(p, three, Signedness::Unsigned, "b")
        .expect("lshr builds");
    let shifted = fb.left_shift(p, three, "c").expect("shl builds");
    let s = fb.int_add(arith, logical, "d").expect("add builds");
    let out = fb.int_add(s, shifted, "out").expect("add builds");
    fb.ret(Some(out.into())).expect("ret builds");

    let ir = module.ir_text();
    assert_eq!(
        occurrences(&ir, "ashr"),
        1,
        "sign_extend = true must emit `ashr`:\n{ir}"
    );
    assert_eq!(
        occurrences(&ir, "lshr"),
        1,
        "sign_extend = false must emit `lshr`:\n{ir}"
    );
    assert_eq!(
        occurrences(&ir, "shl "),
        1,
        "left_shift must emit `shl`:\n{ir}"
    );
    assert_valid!(module);
}

/// `sitofp` and `uitofp` disagree on exactly one input class — the values
/// with the top bit set — and agree everywhere else, so a swap survives any
/// test that only converts small positives.
#[test]
fn test_int_to_float_conversions_emit_the_opcode_their_signedness_names() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let f64t = ctx.types().float(FloatBits::B64);
    let fb = builder.ir();

    let p = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();
    let signed = fb
        .int_to_float(p, f64t, Signedness::Signed, "a")
        .expect("sitofp builds");
    let unsigned = fb
        .int_to_float(p, f64t, Signedness::Unsigned, "b")
        .expect("uitofp builds");
    let sum = fb.float_add(signed, unsigned, "c").expect("fadd builds");
    let back = fb
        .float_compare(FloatCmp::Eq, sum, sum, "d")
        .expect("fcmp builds");
    let out = fb
        .int_z_extend(back.as_int(), ctx.types().int(IntBits::B64), "out")
        .expect("zext builds");
    fb.ret(Some(out.into())).expect("ret builds");

    let ir = module.ir_text();
    assert_eq!(
        occurrences(&ir, "sitofp"),
        1,
        "signed_int_to_float must emit `sitofp`:\n{ir}"
    );
    assert_eq!(
        occurrences(&ir, "uitofp"),
        1,
        "unsigned_int_to_float must emit `uitofp`:\n{ir}"
    );
    assert_valid!(module);
}

/// The float family, each pinned to its own opcode. `fsub` contains `sub` and
/// `fneg` contains `neg`, so the assertions carry the `= ` prefix rather than
/// matching a substring of a sibling.
#[test]
fn test_float_arithmetic_emits_one_instruction_per_operation() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let f64t = ctx.types().float(FloatBits::B64);
    let fb = builder.ir();

    // A loaded value, not a constant: two constant operands fold in the
    // builder and the instruction never reaches the module.
    let slot = fb.alloca_in_entry(f64t, "s").expect("alloca builds");
    fb.store(slot, f64t.const_value(3.0)).expect("store builds");
    let x = fb.load(f64t, slot, "x").expect("load builds");

    let a = fb.float_add(x, x, "a").expect("fadd builds");
    let b = fb.float_sub(a, x, "b").expect("fsub builds");
    let c = fb.float_mul(b, x, "c").expect("fmul builds");
    let d = fb.float_div(c, x, "d").expect("fdiv builds");
    let e = fb.float_rem(d, x, "e").expect("frem builds");
    let g = fb.float_neg(e, "g").expect("fneg builds");

    let flag = fb
        .float_compare(FloatCmp::Lt, g, x, "h")
        .expect("fcmp builds");
    let out = fb
        .int_z_extend(flag.as_int(), ctx.types().int(IntBits::B64), "out")
        .expect("zext builds");
    fb.ret(Some(out.into())).expect("ret builds");

    let ir = module.ir_text();
    for op in [
        "= fadd ", "= fsub ", "= fmul ", "= fdiv ", "= frem ", "= fneg ",
    ] {
        assert_eq!(
            occurrences(&ir, op),
            1,
            "`{op}` must be emitted exactly once:\n{ir}"
        );
    }
    assert_valid!(module);
}

/// `int_neg` is `0 - value`, and the direction matters: `value - 0` is the
/// identity and would pass any test that only checks for a `sub`.
#[test]
fn test_int_neg_subtracts_the_value_from_zero() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let p = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();
    let n = fb.int_neg(p, "n").expect("neg builds");
    fb.ret(Some(n.into())).expect("ret builds");

    let ir = module.ir_text();
    assert!(
        ir.contains("sub i64 0, "),
        "int_neg must subtract from zero, not subtract zero:\n{ir}"
    );
    assert_valid!(module);
}

/// The i64-only guard, swept across the mission's boundary set. The widths
/// **above** 64 are the load-bearing half: a guard written `< 64` accepts
/// them, and the 128-bit sign-extend the body performs would then be a
/// truncation the caller never asked for.
#[test]
fn test_mulhi_signed_refuses_every_width_other_than_64() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    for bits in [1u32, 7, 8, 32, 63, 65, 127, 128] {
        let t = int_of_width(&ctx, bits);
        for (label, l, m) in [
            ("both", t.const_zero(), t.const_zero()),
            ("left", t.const_zero(), i64t.const_zero()),
            ("right", i64t.const_zero(), t.const_zero()),
        ] {
            assert!(
                matches!(fb.mulhi_signed(l, m, "x"), Err(IrError::Shape { .. })),
                "an i{bits} operand ({label}) must be refused: mulhi_signed's \
                 sign-extend to i128 is only a widening for i64"
            );
        }
    }
    // The one accepted width, so the sweep cannot pass by refusing everything.
    assert!(
        fb.mulhi_signed(i64t.const_zero(), i64t.const_zero(), "ok")
            .is_ok(),
        "i64 operands are the width the op is defined on"
    );
}

/// The UB shapes of signed division (`x / 0`, `INT_MIN / -1`) are documented
/// as the **caller's** obligation. Pinning that here states which side of the
/// boundary the guard lives on: a kernel that silently started refusing them
/// would move the obligation without anyone noticing, and a caller that had
/// been emitting its own guard would keep emitting it.
#[test]
fn test_int_signed_div_leaves_the_ub_shapes_to_the_caller() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let p = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();
    assert!(
        fb.int_signed_div(p, i64t.const_zero(), "z").is_ok(),
        "division by a constant zero is the caller's guard, not the kernel's"
    );
    assert!(
        fb.int_signed_div(
            i64t.const_bits(i64::MIN as u64, SignFill::SignExtended),
            i64t.const_all_ones(),
            "m"
        )
        .is_ok(),
        "INT_MIN / -1 is the caller's guard, not the kernel's"
    );
}
