//! Emission coverage for the atomic ops and fences — each built in a function that must pass `module.verify()`.

use axle_common::IntBits;

use crate::atomics::{Ordering, RmwOp, SyncScope};
use crate::ir::{Context, IrError};
use crate::tests::i64_fn_fixture;
use crate::widths::SignFill;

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
