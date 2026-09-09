//! The arithmetic / cast surface of `builder/arith.rs`, attacked at the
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

use std::num::NonZeroU32;

use axle_common::IntKind;
use inkwell::context::Context;
use inkwell::types::IntType;

use super::i64_fn_fixture;
use crate::{FnBuilder, IrError};

/// How many times `needle` occurs in the printed module. Occurrence *counts*
/// rather than `contains`: an op emitted twice and its sibling not at all
/// still satisfies a `contains` pair.
fn occurrences(ir: &str, needle: &str) -> usize {
    ir.matches(needle).count()
}

/// The LLVM integer type of an arbitrary width, for the boundary sweeps.
fn int_of_width(ctx: &Context, bits: u32) -> IntType<'_> {
    let width = NonZeroU32::new(bits).expect("the sweeps never ask for a zero-width integer");
    ctx.custom_width_int_type(width)
        .expect("LLVM carries integers far wider than the sweep's ceiling")
}

/// `sdiv` / `udiv` / `srem` / `urem` are four different machine instructions
/// selected by two booleans a wrapper can invert silently. Each must appear
/// exactly once: the operand is a parameter, so nothing folds and the count
/// is the wrapper's own doing.
#[test]
fn test_int_div_and_rem_emit_the_opcode_their_signedness_names() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let p = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();
    let d = i64t.const_int(7, false);
    let sd = fb.int_signed_div(p, d, "a").expect("sdiv builds");
    let ud = fb.int_unsigned_div(p, d, "b").expect("udiv builds");
    let sr = fb.int_signed_rem(p, d, "c").expect("srem builds");
    let ur = fb.int_unsigned_rem(p, d, "d").expect("urem builds");
    let q = fb.int_add(sd, ud, "e").expect("add builds");
    let r = fb.int_add(sr, ur, "g").expect("add builds");
    let out = fb.int_add(q, r, "out").expect("add builds");
    fb.ret(Some(&out)).expect("ret builds");

    let ir = module.print_to_string().to_string();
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
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let p = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();
    let three = i64t.const_int(3, false);
    // Names are single letters so the SSA names cannot themselves contain the
    // opcode text the assertions count.
    let arith = fb.right_shift(p, three, true, "a").expect("ashr builds");
    let logical = fb.right_shift(p, three, false, "b").expect("lshr builds");
    let shifted = fb.left_shift(p, three, "c").expect("shl builds");
    let s = fb.int_add(arith, logical, "d").expect("add builds");
    let out = fb.int_add(s, shifted, "out").expect("add builds");
    fb.ret(Some(&out)).expect("ret builds");

    let ir = module.print_to_string().to_string();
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
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let f64t = ctx.f64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let p = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();
    let signed = fb.signed_int_to_float(p, f64t, "a").expect("sitofp builds");
    let unsigned = fb
        .unsigned_int_to_float(p, f64t, "b")
        .expect("uitofp builds");
    let sum = fb.float_add(signed, unsigned, "c").expect("fadd builds");
    let back = fb
        .float_compare(inkwell::FloatPredicate::OEQ, sum, sum, "d")
        .expect("fcmp builds");
    let out = fb
        .int_z_extend(back.as_int(), ctx.i64_type(), "out")
        .expect("zext builds");
    fb.ret(Some(&out)).expect("ret builds");

    let ir = module.print_to_string().to_string();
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
    let ctx = Context::create();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let f64t = ctx.f64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    // A loaded value, not a constant: two constant operands fold in the
    // builder and the instruction never reaches the module.
    let slot = fb.alloca_in_entry(f64t, "s").expect("alloca builds");
    fb.store(slot, f64t.const_float(3.0)).expect("store builds");
    let x = fb
        .load(f64t, slot, "x")
        .expect("load builds")
        .into_float_value();

    let a = fb.float_add(x, x, "a").expect("fadd builds");
    let b = fb.float_sub(a, x, "b").expect("fsub builds");
    let c = fb.float_mul(b, x, "c").expect("fmul builds");
    let d = fb.float_div(c, x, "d").expect("fdiv builds");
    let e = fb.float_rem(d, x, "e").expect("frem builds");
    let g = fb.float_neg(e, "g").expect("fneg builds");

    let flag = fb
        .float_compare(inkwell::FloatPredicate::OLT, g, x, "h")
        .expect("fcmp builds");
    let out = fb
        .int_z_extend(flag.as_int(), ctx.i64_type(), "out")
        .expect("zext builds");
    fb.ret(Some(&out)).expect("ret builds");

    let ir = module.print_to_string().to_string();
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
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    let p = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();
    let n = fb.int_neg(p, "n").expect("neg builds");
    fb.ret(Some(&n)).expect("ret builds");

    let ir = module.print_to_string().to_string();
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
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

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
    let ctx = Context::create();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let p = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();
    assert!(
        fb.int_signed_div(p, i64t.const_zero(), "z").is_ok(),
        "division by a constant zero is the caller's guard, not the kernel's"
    );
    assert!(
        fb.int_signed_div(
            i64t.const_int(i64::MIN as u64, true),
            i64t.const_all_ones(),
            "m"
        )
        .is_ok(),
        "INT_MIN / -1 is the caller's guard, not the kernel's"
    );
}

/// Truncate then re-widen at the boundary widths. The two extensions must be
/// distinguishable in the IR — `zext` on a truncated negative value is a
/// different number from `sext`, and the wrappers are one call apart.
#[test]
fn test_int_truncate_and_extend_round_trip_at_boundary_widths() {
    for bits in [1u32, 7, 8, 63] {
        let ctx = Context::create();
        let (module, builder, f) = i64_fn_fixture(&ctx);
        let i64t = ctx.i64_type();
        let fb = FnBuilder::new(&ctx, &builder);

        let p = f
            .get_nth_param(0)
            .expect("the fixture takes one i64")
            .into_int_value();
        let narrow = int_of_width(&ctx, bits);
        let t = fb.int_truncate(p, narrow, "a").expect("trunc builds");
        assert_eq!(
            t.get_type().get_bit_width(),
            bits,
            "the truncation must land on the width the caller named"
        );
        let s = fb.int_s_extend(t, i64t, "b").expect("sext builds");
        let z = fb.int_z_extend(t, i64t, "c").expect("zext builds");
        let out = fb.int_add(s, z, "out").expect("add builds");
        fb.ret(Some(&out)).expect("ret builds");

        let ir = module.print_to_string().to_string();
        assert_eq!(occurrences(&ir, "trunc "), 1, "one trunc at i{bits}:\n{ir}");
        assert_eq!(occurrences(&ir, "sext "), 1, "one sext at i{bits}:\n{ir}");
        assert_eq!(occurrences(&ir, "zext "), 1, "one zext at i{bits}:\n{ir}");
        assert_valid!(module);
    }
}

/// A width equal to the source is **not** refused: LLVM's cast builder
/// answers a same-width truncation with the operand itself, so no `trunc`
/// instruction exists and the value is returned unchanged.
///
/// Pinned rather than assumed, because it is a trap in the caller's
/// direction: a lowerer that computes a target width and calls this
/// believing a narrowing always happens gets its original value back, with
/// its original range, and nothing anywhere says the narrowing was skipped.
/// The `narrower` precondition in the doc is the caller's obligation, and
/// this is what its violation looks like.
#[test]
fn test_int_truncate_to_the_same_width_returns_the_operand_unchanged() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let p = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();
    let same = fb
        .int_truncate(p, i64t, "same")
        .expect("a same-width truncation is accepted, as a no-op");
    assert_eq!(
        same, p,
        "the operand comes back as itself — no narrowing took place"
    );
    fb.ret(Some(&same)).expect("ret builds");

    let ir = module.print_to_string().to_string();
    assert_eq!(
        occurrences(&ir, "trunc "),
        0,
        "no instruction is emitted for a same-width truncation:
{ir}"
    );
    assert_valid!(module);
}

/// `ptrtoint` / `inttoptr` are inverses, and both are in the kernel because
/// the ABI paths ride them. The pair is asserted on the emitted opcodes: a
/// wrapper forwarding to the wrong direction still type-checks in Rust,
/// because both take and return values the other side accepts.
#[test]
fn test_ptr_to_int_and_int_to_ptr_emit_both_directions() {
    let ctx = Context::create();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let slot = fb.alloca_in_entry(i64t, "s").expect("alloca builds");
    let addr = fb.ptr_to_int(slot, i64t, "a").expect("ptrtoint builds");
    let back = fb
        .int_to_ptr(addr, fb.opaque_ptr_type(), "b")
        .expect("inttoptr builds");
    let same = fb
        .ptr_compare(inkwell::IntPredicate::EQ, slot, back, "c")
        .expect("icmp builds");
    let out = fb
        .int_z_extend(same.as_int(), i64t, "out")
        .expect("zext builds");
    fb.ret(Some(&out)).expect("ret builds");

    let ir = module.print_to_string().to_string();
    assert_eq!(
        occurrences(&ir, "ptrtoint"),
        1,
        "ptr_to_int must emit `ptrtoint`:\n{ir}"
    );
    assert_eq!(
        occurrences(&ir, "inttoptr"),
        1,
        "int_to_ptr must emit `inttoptr`:\n{ir}"
    );
    assert_valid!(module);
}

/// The generic `IntMathValue` / `FloatMathValue` bounds claim the same
/// wrappers serve the SIMD path. That claim is only worth a test that
/// actually passes vectors: a lane-wise `select` needs a `<N x i1>` condition
/// LLVM rejects if the wrapper narrowed the bound to a scalar `i1`.
#[test]
fn test_the_arith_wrappers_serve_the_lane_wise_path() {
    let ctx = Context::create();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i32t = ctx.i32_type();
    let i64t = ctx.i64_type();
    let v4i32 = i32t.vec_type(4);
    let fb = FnBuilder::new(&ctx, &builder);

    let slot = fb.alloca_in_entry(v4i32, "v").expect("alloca builds");
    fb.store(slot, v4i32.const_zero()).expect("store builds");
    let lanes = fb
        .load(v4i32, slot, "l")
        .expect("load builds")
        .into_vector_value();

    let doubled = fb.int_add(lanes, lanes, "a").expect("lane-wise add builds");
    let wide = fb
        .int_s_extend(doubled, i64t.vec_type(4), "b")
        .expect("lane-wise sext builds");
    let mask = ctx.bool_type().vec_type(4).const_zero();
    let picked = fb
        .blend(mask, wide, wide, "c")
        .expect("lane-wise select builds");

    assert!(
        picked.is_vector_value(),
        "a lane-wise select must yield a vector, not a scalar"
    );
    fb.ret(Some(&i64t.const_zero())).expect("ret builds");
    assert_valid!(module);
}

/// `const_of_kind` is where a source literal stops being a mathematical
/// integer. It is swept over every kind at min, max, and one step past each
/// end — the values where a "fits, so pass it through" implementation and the
/// two's-complement reduction the hardware performs disagree.
#[test]
fn test_const_of_kind_reduces_out_of_window_values_the_way_the_hardware_does() {
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    for kind in IntKind::ALL {
        for value in [kind.min(), kind.min() - 1, 0, kind.max(), kind.max() + 1] {
            let c = fb.const_of_kind(kind, value);
            assert_eq!(
                c.get_type().get_bit_width(),
                kind.bits(),
                "{kind:?} must lower to its own width"
            );
            let got: Option<i128> = if kind.is_signed() {
                c.get_sign_extended_constant().map(i128::from)
            } else {
                c.get_zero_extended_constant().map(i128::from)
            };
            assert_eq!(
                got,
                Some(kind.wrap(value)),
                "{kind:?} handed {value} must carry the two's-complement \
                 reduction the emitted code would compute"
            );
        }
    }
}

/// LLVM integers carry no signedness — it lives on the instructions. A
/// mapping that returned a different type for `i32` and `u32` would make
/// every signed/unsigned pair mutually un-assignable at the LLVM level.
#[test]
fn test_int_type_of_maps_width_only_and_ignores_signedness() {
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    for kind in IntKind::ALL {
        assert_eq!(
            fb.int_type_of(kind).get_bit_width(),
            kind.bits(),
            "{kind:?} must map to its own bit width"
        );
        assert_eq!(
            fb.int_type_of(kind),
            fb.int_type_of(kind.flip_sign()),
            "{kind:?} and its opposite signedness are the same LLVM type"
        );
    }
}
