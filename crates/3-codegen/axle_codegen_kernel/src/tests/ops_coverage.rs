//! Emission coverage — every [`FnBuilder`] op that builds an
//! instruction is exercised inside a function that must pass
//! `module.verify()`, so a broken wrapper (wrong builder call, wrong
//! operand order) reddens here instead of shipping invalid IR.

use inkwell::context::Context;
use inkwell::{AtomicOrdering, AtomicRMWBinOp};

use super::i64_fn_fixture;
use crate::atomics::SyncScope;
use crate::builder::{FloatCmp, IntCmp};
use crate::calls::CallArgs;
use crate::ir::FnBuilder;

#[test]
fn arithmetic_and_pointer_ops_build_valid_ir() {
    let ctx = Context::create();
    let module = ctx.create_module("t");
    let builder = ctx.create_builder();
    let i64t = ctx.i64_type();
    let i32t = ctx.i32_type();
    let f = module.add_function("f", i64t.fn_type(&[i32t.into()], false), None);
    builder.position_at_end(ctx.append_basic_block(f, "entry"));
    let fb = FnBuilder::new(&ctx, &builder);

    let p = f.get_nth_param(0).unwrap().into_int_value();
    let widened = fb.int_s_extend(p, i64t, "sext").unwrap();
    let zwidened = fb.int_z_extend(p, i64t, "zext").unwrap();
    let sum = fb.int_add(widened, zwidened, "add").unwrap();
    let diff = fb.int_sub(sum, i64t.const_int(1, false), "sub").unwrap();
    let prod = fb.int_mul(diff, i64t.const_int(2, false), "mul").unwrap();
    let bumped = fb
        .int_nsw_add(prod, i64t.const_int(1, false), "nsw")
        .unwrap();
    let masked = fb.and(bumped, i64t.const_int(0xff, false), "and").unwrap();

    let slot = fb.alloca(i64t, "s").unwrap();
    let null_test = fb.is_null(slot, "isn").unwrap();
    let notnull = fb.is_not_null(slot, "isnn").unwrap();
    let addr = fb.ptr_to_int(slot, i64t, "p2i").unwrap();
    let cond_sum = fb.cond_and(null_test, notnull, "and2").unwrap();
    let picked = fb
        .select(cond_sum, masked, addr, "sel")
        .unwrap()
        .into_int_value();
    fb.ret(Some(&picked)).unwrap();

    assert_valid!(module);
}

#[test]
fn memory_ops_build_valid_ir() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let i8t = ctx.i8_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let src = fb.alloca(i64t, "src").unwrap();
    let dst = fb.alloca(i64t, "dst").unwrap();
    let p = f.get_nth_param(0).unwrap().into_int_value();
    let store_inst = fb.store(src, p).unwrap();
    // Insert an extra slot before the store via position_before, then
    // resume at the block end.
    fb.position_before(&store_inst);
    fb.alloca(i64t, "early").unwrap();
    let entry = fb.insert_block().unwrap();
    fb.position(entry);

    fb.memset(dst, 8, i8t.const_zero(), i64t.const_int(8, false))
        .unwrap();
    fb.memcpy(dst, 8, src, 8, i64t.const_int(8, false)).unwrap();
    let loaded = fb.load(i64t, dst, "ld").unwrap().into_int_value();
    fb.ret(Some(&loaded)).unwrap();

    assert_valid!(module);
}

#[test]
fn bitwise_and_cast_ops_build_valid_ir() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let p = f.get_nth_param(0).unwrap().into_int_value();
    let x = fb.xor(p, i64t.const_int(0b1010, false), "xor").unwrap();
    let o = fb.or(x, i64t.const_int(1, false), "or").unwrap();
    let n = fb.not(o, "not").unwrap();
    // Already at the target width: both *_or_bit_cast forms take the
    // bit-cast path.
    let s = fb.int_s_extend_or_bit_cast(n, i64t, "sbc").unwrap();
    let z = fb.int_z_extend_or_bit_cast(s, i64t, "zbc").unwrap();
    let as_f64 = fb.bit_cast(z, ctx.f64_type(), "bc").unwrap();
    let back = fb.bit_cast(as_f64, i64t, "bc2").unwrap().into_int_value();
    let flag = fb.const_bool(true);
    let wide_flag = fb.int_z_extend(flag.as_int(), i64t, "flag").unwrap();
    let out = fb.int_add(back, wide_flag, "out").unwrap();
    fb.ret(Some(&out)).unwrap();

    assert_valid!(module);
}

#[test]
fn float_ops_build_valid_ir() {
    let ctx = Context::create();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let f64t = ctx.f64_type();
    let f32t = ctx.f32_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let a = f64t.const_float(1.5);
    let narrowed = fb.float_trunc(a, f32t, "trunc").unwrap();
    let widened = fb.float_ext(narrowed, f64t, "ext").unwrap();
    let cmp = fb
        .float_compare(FloatCmp::Lt, widened, f64t.const_float(2.0), "lt")
        .unwrap();
    let out = fb.int_z_extend(cmp.as_int(), i64t, "zext").unwrap();
    fb.ret(Some(&out)).unwrap();

    assert_valid!(module);
}

#[test]
fn phi_seal_with_zero_incomings_is_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    fb.position(fb.insert_block().unwrap());
    let phi = fb.phi_seal(ctx.i64_type(), "empty").unwrap();
    assert!(
        matches!(phi.seal(), Err(crate::ir::IrError::Shape { .. })),
        "sealing a φ with no incoming edges must be a Shape error, not invalid IR"
    );
}

#[test]
fn phi_seal_with_mismatched_incoming_type_is_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let entry = fb.insert_block().unwrap();
    fb.position(entry);
    // An i64 φ fed an i32 incoming — a type-inconsistent φ that only
    // `verify()` would otherwise catch. `add_incoming` stays chainable; the
    // mismatch surfaces at `seal`.
    let mut phi = fb.phi_seal(ctx.i64_type(), "bad").unwrap();
    phi.add_incoming(&ctx.i32_type().const_int(1, false), entry);
    assert!(
        matches!(phi.seal(), Err(crate::ir::IrError::Shape { .. })),
        "sealing a φ whose incoming type differs from the φ type must be a Shape error"
    );
}

#[test]
fn switch_and_phi_seal_build_valid_ir() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let p = f.get_nth_param(0).unwrap().into_int_value();
    let case1 = fb.append("case1").unwrap();
    let case2 = fb.append("case2").unwrap();
    let default = fb.append("default").unwrap();
    let merge = fb.append("merge").unwrap();
    fb.switch(
        p,
        default,
        &[
            (i64t.const_int(1, false), case1),
            (i64t.const_int(2, false), case2),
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
    phi.add_incoming(&i64t.const_int(10, false), case1)
        .add_incoming(&i64t.const_int(20, false), case2)
        .add_incoming(&i64t.const_zero(), default);
    let out = phi.seal().unwrap();
    fb.ret(Some(&out)).unwrap();

    assert_valid!(module);
}

#[test]
fn call_and_global_string_build_valid_ir() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let callee = module.add_function("g", i64t.fn_type(&[i64t.into()], false), None);
    let fb = FnBuilder::new(&ctx, &builder);

    let p = f.get_nth_param(0).unwrap().into_int_value();
    let site = fb.call(callee, &CallArgs::new().and(p), "call").unwrap();
    let returned = match site.try_as_basic_value() {
        inkwell::values::ValueKind::Basic(v) => v.into_int_value(),
        inkwell::values::ValueKind::Instruction(_) => {
            panic!("g returns i64, so the call yields a basic value")
        }
    };

    let text = fb.global_string_ptr("hello", "str").unwrap();
    let text_ptr = text.as_pointer_value();
    let same = fb
        .ptr_compare(IntCmp::Eq, text_ptr, text_ptr, "eq")
        .unwrap();
    let bump = fb.int_z_extend(same.as_int(), i64t, "z").unwrap();
    let out = fb.int_add(returned, bump, "out").unwrap();
    fb.ret(Some(&out)).unwrap();

    assert_valid!(module);
}

#[test]
fn atomicrmw_add_and_sub_build_valid_ir() {
    let ctx = Context::create();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i32t = ctx.i32_type();
    let fb = FnBuilder::new(&ctx, &builder);

    // A stack i32 stands in for the refcount field; the two atomicrmw ops
    // mirror the inlined inc (`add … monotonic`) and dec (`sub … release`).
    let slot = fb.alloca_in_entry(i32t, "count").unwrap();
    let one = i32t.const_int(1, false);
    let prev_inc = fb
        .atomicrmw(
            AtomicRMWBinOp::Add,
            slot,
            one,
            AtomicOrdering::Monotonic,
            "inc",
        )
        .unwrap();
    let prev_dec = fb
        .atomicrmw(
            AtomicRMWBinOp::Sub,
            slot,
            one,
            AtomicOrdering::Release,
            "dec",
        )
        .unwrap();
    // A fence is void-typed, so it takes no SSA name.
    fb.fence(AtomicOrdering::Acquire, SyncScope::System)
        .unwrap();
    let sum = fb.int_add(prev_inc, prev_dec, "sum").unwrap();
    let wide = fb.int_z_extend(sum, ctx.i64_type(), "wide").unwrap();
    fb.ret(Some(&wide)).unwrap();

    let ir = module.print_to_string().to_string();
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

#[test]
fn atomicrmw_unordered_is_a_builder_error() {
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i32t = ctx.i32_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let slot = fb.alloca_in_entry(i32t, "count").unwrap();
    // `Unordered` is invalid for a read-modify-write; inkwell rejects it and
    // the kernel surfaces the error rather than emitting invalid IR.
    let bad = fb.atomicrmw(
        AtomicRMWBinOp::Add,
        slot,
        i32t.const_int(1, false),
        AtomicOrdering::Unordered,
        "bad",
    );
    assert!(
        bad.is_err(),
        "an Unordered atomicrmw ordering must be a builder error"
    );
}

/// Each scope reaches the instruction it names.
///
/// The failure this catches is silent and severe: a cross-thread release fence
/// emitted as `syncscope("singlethread")` orders nothing against the thread it
/// was handing off to, and the program races. Both directions are asserted, so
/// an inverted mapping cannot pass by being wrong twice.
#[test]
fn test_a_fence_carries_the_scope_it_was_given() {
    let ctx = Context::create();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    fb.fence(AtomicOrdering::Release, SyncScope::System)
        .expect("a system-wide fence");
    fb.fence(AtomicOrdering::Acquire, SyncScope::SingleThread)
        .expect("a thread-local fence");
    fb.ret(Some(&ctx.i64_type().const_zero()))
        .expect("the fixture returns");

    assert_valid!(module);
    let ir = module.print_to_string().to_string();
    assert!(
        ir.contains("fence release") && !ir.contains(r#"fence syncscope("singlethread") release"#),
        "the system scope prints no syncscope clause:\n{ir}"
    );
    assert!(
        ir.contains(r#"fence syncscope("singlethread") acquire"#),
        "the single-thread scope prints its clause:\n{ir}"
    );
}
