//! Emission coverage — every [`FnBuilder`] op that builds an
//! instruction is exercised inside a function that must pass
//! `module.verify()`, so a broken wrapper (wrong builder call, wrong
//! operand order) reddens here instead of shipping invalid IR.

use axle_common::IntBits;

use super::i64_fn_fixture;
use crate::atomics::{Ordering, RmwOp, SyncScope};
use crate::builder::{call_site_basic, FloatCmp, IntCmp, Signedness};
use crate::calls::{CallArgs, FnParams};
use crate::ir::{Context, IrError, Value};
use crate::types::FloatBits;
use crate::widths::SignFill;

#[test]
fn arithmetic_and_pointer_ops_build_valid_ir() {
    let ctx = Context::new();
    let module = ctx.open_module("t");
    let builder = ctx.open_builder();
    let i64t = ctx.types().int(IntBits::B64);
    let i32t = ctx.types().int(IntBits::B32);
    let f = module.declare_function("f", FnParams::new().and(i32t).fn_type(i64t), None);
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    let fb = builder.ir();

    let p = f.param(0).and_then(Value::as_int).unwrap();
    let widened = fb.int_s_extend(p, i64t, "sext").unwrap();
    let zwidened = fb.int_z_extend(p, i64t, "zext").unwrap();
    let sum = fb.int_add(widened, zwidened, "add").unwrap();
    let diff = fb
        .int_sub(sum, i64t.const_bits(1, SignFill::Zeroed), "sub")
        .unwrap();
    let prod = fb
        .int_mul(diff, i64t.const_bits(2, SignFill::Zeroed), "mul")
        .unwrap();
    let bumped = fb
        .int_nsw_add(prod, i64t.const_bits(1, SignFill::Zeroed), "nsw")
        .unwrap();
    let masked = fb
        .and(bumped, i64t.const_bits(0xff, SignFill::Zeroed), "and")
        .unwrap();

    let slot = fb.alloca(i64t, "s").unwrap();
    let null_test = fb.is_null(slot, "isn").unwrap();
    let notnull = fb.is_not_null(slot, "isnn").unwrap();
    let addr = fb.ptr_to_int(slot, i64t, "p2i").unwrap();
    let cond_sum = fb.cond_and(null_test, notnull, "and2").unwrap();
    let picked = fb.select(cond_sum, masked, addr, "sel").unwrap();
    fb.ret(Some(picked.into())).unwrap();

    assert_valid!(module);
}

#[test]
fn memory_ops_build_valid_ir() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let i8t = ctx.types().int(IntBits::B8);
    let fb = builder.ir();

    let src = fb.alloca(i64t, "src").unwrap();
    let dst = fb.alloca(i64t, "dst").unwrap();
    let p = f.param(0).and_then(Value::as_int).unwrap();
    let store_inst = fb.store(src, p).unwrap();
    // Insert an extra slot before the store via position_before, then
    // resume at the block end.
    fb.position_before(store_inst);
    fb.alloca(i64t, "early").unwrap();
    let entry = fb.insert_block().unwrap();
    fb.position(entry);

    fb.memset(
        dst,
        8,
        i8t.const_zero(),
        i64t.const_bits(8, SignFill::Zeroed),
    )
    .unwrap();
    fb.memcpy(dst, 8, src, 8, i64t.const_bits(8, SignFill::Zeroed))
        .unwrap();
    let loaded = fb.load(i64t, dst, "ld").unwrap();
    fb.ret(Some(loaded.into())).unwrap();

    assert_valid!(module);
}

/// A bulk memory op's `align` operand is validated **at the door**: a value
/// LLVM's `Align` has no encoding for (`0`, `3`) is refused before any
/// instruction is emitted, rather than reaching the intrinsic as invalid IR.
#[test]
fn memory_ops_refuse_a_non_power_of_two_alignment() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let i8t = ctx.types().int(IntBits::B8);
    let fb = builder.ir();
    let dst = fb.alloca(i64t, "dst").unwrap();
    for bad in [0u32, 3, 12] {
        assert!(
            fb.memset(
                dst,
                bad,
                i8t.const_zero(),
                i64t.const_bits(8, SignFill::Zeroed)
            )
            .is_err(),
            "memset align {bad} must be refused"
        );
        assert!(
            fb.memcpy(dst, bad, dst, 8, i64t.const_bits(8, SignFill::Zeroed))
                .is_err(),
            "memcpy align {bad} must be refused"
        );
        assert!(
            fb.memmove(dst, 8, dst, bad, i64t.const_bits(8, SignFill::Zeroed))
                .is_err(),
            "memmove align {bad} must be refused"
        );
    }
    let ir = module.ir_text();
    assert!(!ir.contains("memset"), "a refused op emits nothing:\n{ir}");
    assert!(!ir.contains("memcpy"), "a refused op emits nothing:\n{ir}");
}

#[test]
fn bitwise_and_cast_ops_build_valid_ir() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let p = f.param(0).and_then(Value::as_int).unwrap();
    let x = fb
        .xor(p, i64t.const_bits(0b1010, SignFill::Zeroed), "xor")
        .unwrap();
    let o = fb
        .or(x, i64t.const_bits(1, SignFill::Zeroed), "or")
        .unwrap();
    let n = fb.not(o, "not").unwrap();
    // Already at the target width, so both signednesses take the bit-cast
    // path rather than emitting an extension.
    let s = fb.int_widen(n, i64t, Signedness::Signed, "sbc").unwrap();
    let z = fb.int_widen(s, i64t, Signedness::Unsigned, "zbc").unwrap();
    let as_f64 = fb
        .bit_cast(z, ctx.types().float(FloatBits::B64), "bc")
        .unwrap();
    let back = fb.bit_cast(as_f64, i64t, "bc2").unwrap();
    let flag = fb.const_bool(true);
    let wide_flag = fb.int_z_extend(flag.as_int(), i64t, "flag").unwrap();
    let out = fb.int_add(back, wide_flag, "out").unwrap();
    fb.ret(Some(out.into())).unwrap();

    assert_valid!(module);
}

#[test]
fn float_ops_build_valid_ir() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let f64t = ctx.types().float(FloatBits::B64);
    let f32t = ctx.types().float(FloatBits::B32);
    let fb = builder.ir();

    let a = f64t.const_value(1.5);
    let narrowed = fb.float_trunc(a, f32t, "trunc").unwrap();
    let widened = fb.float_ext(narrowed, f64t, "ext").unwrap();
    let cmp = fb
        .float_compare(FloatCmp::Lt, widened, f64t.const_value(2.0), "lt")
        .unwrap();
    let out = fb.int_z_extend(cmp.as_int(), i64t, "zext").unwrap();
    fb.ret(Some(out.into())).unwrap();

    assert_valid!(module);
}

#[test]
fn phi_seal_with_zero_incomings_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    fb.position(fb.insert_block().unwrap());
    let phi = fb.phi_seal(ctx.types().int(IntBits::B64), "empty").unwrap();
    assert!(
        matches!(phi.seal(), Err(crate::ir::IrError::Shape { .. })),
        "sealing a φ with no incoming edges must be a Shape error, not invalid IR"
    );
}

#[test]
fn phi_seal_with_mismatched_incoming_type_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let entry = fb.insert_block().unwrap();
    fb.position(entry);
    // An i64 φ fed an i32 incoming — a type-inconsistent φ that only
    // `verify()` would otherwise catch. `add_incoming` stays chainable; the
    // mismatch surfaces at `seal`.
    let mut phi = fb.phi_seal(ctx.types().int(IntBits::B64), "bad").unwrap();
    phi.add_incoming(
        ctx.types()
            .int(IntBits::B32)
            .const_bits(1, SignFill::Zeroed),
        entry,
    );
    assert!(
        matches!(phi.seal(), Err(crate::ir::IrError::Shape { .. })),
        "sealing a φ whose incoming type differs from the φ type must be a Shape error"
    );
}

#[test]
fn switch_and_phi_seal_build_valid_ir() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let p = f.param(0).and_then(Value::as_int).unwrap();
    let case1 = fb.append("case1").unwrap();
    let case2 = fb.append("case2").unwrap();
    let default = fb.append("default").unwrap();
    let merge = fb.append("merge").unwrap();
    fb.switch(
        p,
        default,
        &[
            (i64t.const_bits(1, SignFill::Zeroed), case1),
            (i64t.const_bits(2, SignFill::Zeroed), case2),
        ],
    )
    .unwrap();

    for bb in [case1, case2, default] {
        fb.position(bb);
        fb.br(merge).unwrap();
    }

    fb.position(merge);
    // The two-phase φ: built empty, incomings added once the
    // predecessors exist, then sealed (non-empty checked).
    let mut phi = fb.phi_seal(i64t, "sel").unwrap();
    phi.add_incoming(i64t.const_bits(10, SignFill::Zeroed), case1)
        .add_incoming(i64t.const_bits(20, SignFill::Zeroed), case2)
        .add_incoming(i64t.const_zero(), default);
    let out = phi.seal().unwrap();
    fb.ret(Some(out)).unwrap();

    assert_valid!(module);
}

#[test]
fn call_and_global_string_build_valid_ir() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let callee = module.declare_function("g", FnParams::new().and(i64t).fn_type(i64t), None);
    let fb = builder.ir();

    let p = f.param(0).and_then(Value::as_int).unwrap();
    let site = fb.call(callee, &CallArgs::new().and(p), "call").unwrap();
    let returned = call_site_basic(site)
        .and_then(Value::as_int)
        .expect("g returns i64, so the call yields a basic value");

    let text = fb.global_string_ptr("hello", "str").unwrap();
    let text_ptr = text.address();
    let same = fb
        .ptr_compare(IntCmp::Eq, text_ptr, text_ptr, "eq")
        .unwrap();
    let bump = fb.int_z_extend(same.as_int(), i64t, "z").unwrap();
    let out = fb.int_add(returned, bump, "out").unwrap();
    fb.ret(Some(out.into())).unwrap();

    assert_valid!(module);
}

#[test]
fn atomicrmw_add_and_sub_build_valid_ir() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();

    // A stack i32 stands in for the refcount field; the two atomicrmw ops
    // mirror the inlined inc (`add … monotonic`) and dec (`sub … release`).
    let slot = fb.alloca_in_entry(i32t, "count").unwrap();
    let one = i32t.const_bits(1, SignFill::Zeroed);
    let prev_inc = fb
        .atomicrmw(RmwOp::Add, slot, one, Ordering::Relaxed, "inc")
        .unwrap();
    let prev_dec = fb
        .atomicrmw(RmwOp::Sub, slot, one, Ordering::Release, "dec")
        .unwrap();
    // A fence is void-typed, so it takes no SSA name.
    fb.fence(Ordering::Acquire, SyncScope::System).unwrap();
    let sum = fb.int_add(prev_inc, prev_dec, "sum").unwrap();
    let wide = fb
        .int_z_extend(sum, ctx.types().int(IntBits::B64), "wide")
        .unwrap();
    fb.ret(Some(wide.into())).unwrap();

    let ir = module.ir_text();
    assert!(
        ir.contains("atomicrmw add") && ir.contains("atomicrmw sub"),
        "the kernel op must emit both atomicrmw forms — IR was:\n{ir}"
    );
    assert!(
        ir.contains("monotonic") && ir.contains("release"),
        "the orderings passed through must appear verbatim — IR was:\n{ir}"
    );
    assert_valid!(module);
}

/// The three doors an atomic cell needs beyond `atomicrmw add`: an exchange,
/// an ordered load and store, and a compare-exchange that answers the old value
/// and whether it was swapped.
#[test]
fn test_atomic_load_store_xchg_and_cmpxchg_emit_their_instructions() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();

    let slot = fb.alloca_in_entry(i32t, "cell").unwrap();
    let five = i32t.const_bits(5, SignFill::Zeroed);
    let six = i32t.const_bits(6, SignFill::Zeroed);
    fb.atomic_store(slot, five, Ordering::SequentiallyConsistent)
        .unwrap();
    let swapped_out = fb
        .atomicrmw(
            RmwOp::Xchg,
            slot,
            six,
            Ordering::SequentiallyConsistent,
            "x",
        )
        .unwrap();
    let outcome = fb
        .cmpxchg(slot, six, five, Ordering::AcquireRelease, "c")
        .unwrap();
    let seen = fb
        .atomic_load(i32t, slot, Ordering::SequentiallyConsistent, "l")
        .unwrap();
    let flag = fb
        .int_z_extend(outcome.swapped.as_int(), i32t, "flag")
        .unwrap();
    let total = fb.int_add(swapped_out, seen, "t").unwrap();
    let total = fb.int_add(total, outcome.previous, "t2").unwrap();
    let total = fb.int_add(total, flag, "t3").unwrap();
    let wide = fb
        .int_z_extend(total, ctx.types().int(IntBits::B64), "wide")
        .unwrap();
    fb.ret(Some(wide.into())).unwrap();

    let ir = module.ir_text();
    for needle in [
        "store atomic i32 5, ptr %cell seq_cst",
        "atomicrmw xchg ptr %cell, i32 6 seq_cst",
        "cmpxchg ptr %cell, i32 6, i32 5 acq_rel acquire",
        "load atomic i32, ptr %cell seq_cst",
    ] {
        assert!(ir.contains(needle), "missing `{needle}` — IR was:\n{ir}");
    }
    assert_valid!(module);
}

/// A compare-exchange that releases on success may not release on failure: the
/// failure half is derived, so a caller asking for release gets a legal pair.
#[test]
fn test_cmpxchg_with_release_derives_a_relaxed_failure_ordering() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();

    let slot = fb.alloca_in_entry(i32t, "cell").unwrap();
    let one = i32t.const_bits(1, SignFill::Zeroed);
    fb.cmpxchg(slot, one, one, Ordering::Release, "c").unwrap();
    fb.ret(Some(
        ctx.types()
            .int(IntBits::B64)
            .const_bits(0, SignFill::Zeroed)
            .into(),
    ))
    .unwrap();

    let ir = module.ir_text();
    assert!(
        ir.contains("release monotonic"),
        "the failure ordering must be relaxed — IR was:\n{ir}"
    );
    assert_valid!(module);
}

/// The doors refuse a pairing LLVM has no instruction for, instead of emitting
/// IR that only fails at verification.
#[test]
fn test_an_atomic_load_that_releases_and_a_store_that_acquires_are_refused() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();

    let slot = fb.alloca_in_entry(i32t, "cell").unwrap();
    let one = i32t.const_bits(1, SignFill::Zeroed);
    assert!(fb.atomic_load(i32t, slot, Ordering::Release, "l").is_err());
    assert!(fb
        .atomic_load(i32t, slot, Ordering::AcquireRelease, "l")
        .is_err());
    assert!(fb.atomic_store(slot, one, Ordering::Acquire).is_err());
    assert!(fb
        .atomic_store(slot, one, Ordering::AcquireRelease)
        .is_err());
}

/// A fence that orders nothing is invalid IR; the door refuses it, for both
/// scopes, and the four real orderings are accepted so the refusal is not a
/// blanket one.
#[test]
fn test_a_relaxed_fence_is_refused_and_the_four_real_orderings_are_not() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    for scope in [SyncScope::System, SyncScope::SingleThread] {
        assert!(
            matches!(
                fb.fence(Ordering::Relaxed, scope),
                Err(IrError::Shape { .. })
            ),
            "a relaxed fence must be refused at {scope:?}"
        );
    }
    for ordering in [
        Ordering::Acquire,
        Ordering::Release,
        Ordering::AcquireRelease,
        Ordering::SequentiallyConsistent,
    ] {
        fb.fence(ordering, SyncScope::System)
            .unwrap_or_else(|e| panic!("{ordering:?} is a legal fence: {e:?}"));
    }
    fb.ret(Some(ctx.types().int(IntBits::B64).const_zero().into()))
        .expect("the fixture returns");
    assert_valid!(module);
}

/// Each scope reaches the instruction it names.
///
/// The failure this catches is silent and severe: a cross-thread release fence
/// emitted as `syncscope("singlethread")` orders nothing against the thread it
/// was handing off to, and the program races. Both directions are asserted, so
/// an inverted mapping cannot pass by being wrong twice.
#[test]
fn test_a_fence_carries_the_scope_it_was_given() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    fb.fence(Ordering::Release, SyncScope::System)
        .expect("a system-wide fence");
    fb.fence(Ordering::Acquire, SyncScope::SingleThread)
        .expect("a thread-local fence");
    fb.ret(Some(ctx.types().int(IntBits::B64).const_zero().into()))
        .expect("the fixture returns");

    assert_valid!(module);
    let ir = module.ir_text();
    assert!(
        ir.contains("fence release") && !ir.contains(r#"fence syncscope("singlethread") release"#),
        "the system scope prints no syncscope clause:\n{ir}"
    );
    assert!(
        ir.contains(r#"fence syncscope("singlethread") acquire"#),
        "the single-thread scope prints its clause:\n{ir}"
    );
}
