//! Block guards — one refusal test per guarded op.
//!
//! `require_open_block` is the whole distance between a lowerer that
//! forgot to check liveness and a block carrying two terminators — or an
//! ordinary instruction appended after the one it has. Both are invalid
//! IR that still links, so only `module.verify()` would catch either much
//! later. Each op needs its own refusal test — a single lumped test goes green
//! while one op's guard is missing, and never says which op regressed.
//!
//! The doors reach the guard through the three emission doors, and what needs
//! testing is that they *reach* them: the arithmetic family runs through five
//! shared helpers, and a helper that wraps LLVM's answer itself instead of
//! going through `emit` takes fifteen doors out of the guard's reach with
//! nothing to say so. So the family is represented here by one door per
//! helper.
//!
//! Each test also pins the `Shape` payload: the message names the refused
//! op, so a copy-pasted guard that reports `br` from `cond_br` points the
//! codegen-side diagnostic at the wrong instruction.

use axle_common::IntBits;

use crate::builder::{FloatBits, IntCmp, Packing};
use crate::ir::{Block, Context, FnBuilder, IrError, IrResult, Value};
use crate::tests::{i64_fn_fixture, is_conditional_branch};
use crate::widths::SignFill;

/// Cap the entry block with `ret` and hand back a spare block a second
/// terminator can target.
fn terminate_and_spare<'ctx>(ctx: &'ctx Context, fb: &FnBuilder<'ctx, '_>) -> Block<'ctx> {
    let spare = fb.append("spare").unwrap();
    fb.ret(Some(ctx.types().int(IntBits::B64).const_zero().into()))
        .unwrap();
    assert!(
        fb.is_terminated(),
        "fixture precondition: the block must be terminated"
    );
    spare
}

#[test]
fn test_br_on_a_terminated_block_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let spare = terminate_and_spare(&ctx, &fb);

    assert!(matches!(
        fb.br(spare),
        Err(IrError::Shape {
            invariant: "br on an already-terminated block",
            ..
        })
    ));
}

#[test]
fn test_cond_br_on_a_terminated_block_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let spare = terminate_and_spare(&ctx, &fb);
    let cond = fb.const_bool(true);

    assert!(matches!(
        fb.cond_br(cond, spare, spare),
        Err(IrError::Shape {
            invariant: "cond_br on an already-terminated block",
            ..
        })
    ));
}

#[test]
fn test_ret_on_a_terminated_block_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let _spare = terminate_and_spare(&ctx, &fb);

    assert!(matches!(
        fb.ret(Some(ctx.types().int(IntBits::B64).const_zero().into())),
        Err(IrError::Shape {
            invariant: "ret on an already-terminated block",
            ..
        })
    ));
}

#[test]
fn test_ret_void_on_a_terminated_block_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let _spare = terminate_and_spare(&ctx, &fb);

    // The `None` arm takes the same guard: a void return is a terminator too.
    assert!(matches!(
        fb.ret(None),
        Err(IrError::Shape {
            invariant: "ret on an already-terminated block",
            ..
        })
    ));
}

#[test]
fn test_switch_on_a_terminated_block_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let spare = terminate_and_spare(&ctx, &fb);

    assert!(matches!(
        fb.switch(
            i64t.const_zero(),
            spare,
            &[(i64t.const_bits(1, SignFill::Zeroed), spare)]
        ),
        Err(IrError::Shape {
            invariant: "switch on an already-terminated block",
            ..
        })
    ));
}

#[test]
fn test_unreachable_on_a_terminated_block_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let _spare = terminate_and_spare(&ctx, &fb);

    assert!(matches!(
        fb.unreachable(),
        Err(IrError::Shape {
            invariant: "unreachable on an already-terminated block",
            ..
        })
    ));
}

#[test]
fn test_terminator_guard_reads_the_current_block_not_a_sticky_flag() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let next = fb.append("next").unwrap();
    fb.ret(Some(i64t.const_zero().into())).unwrap();
    assert!(fb.is_terminated(), "entry is terminated");

    // Repositioning must clear the guard: a `Cell<bool>` implementation would
    // stay latched here and refuse every subsequent block's first terminator,
    // silently leaving whole functions unterminated.
    fb.position(next);
    assert!(
        !fb.is_terminated(),
        "a freshly-positioned block carries no terminator"
    );
    fb.ret(Some(i64t.const_bits(1, SignFill::Zeroed).into()))
        .unwrap();

    assert_valid!(module);
}

#[test]
fn test_br_on_an_open_block_emits_the_branch_and_latches_the_guard() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let dst = fb.append("dst").unwrap();
    let inst = fb.br(dst).unwrap();
    assert!(
        !is_conditional_branch(inst),
        "br names one destination and no condition: {}",
        inst.text()
    );
    assert!(
        fb.is_terminated(),
        "br must terminate the block it lands in"
    );

    fb.position(dst);
    fb.ret(Some(i64t.const_zero().into())).unwrap();
    assert_valid!(module);
}

#[test]
fn test_cond_br_on_an_open_block_emits_both_edges() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let then_bb = fb.append("then").unwrap();
    let else_bb = fb.append("else").unwrap();
    let p = f.param(0).and_then(Value::as_int).unwrap();
    let cond = fb
        .int_compare(IntCmp::Ne, p, i64t.const_zero(), "c")
        .unwrap();
    fb.cond_br(cond, then_bb, else_bb).unwrap();

    for (bb, v) in [(then_bb, 1), (else_bb, 2)] {
        fb.position(bb);
        fb.ret(Some(i64t.const_bits(v, SignFill::Zeroed).into()))
            .unwrap();
    }

    let ir = module.ir_text();
    assert!(
        ir.contains("br i1") && ir.contains("label %then") && ir.contains("label %else"),
        "both successors must reach the IR in the order given — IR was:\n{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_unreachable_on_an_open_block_caps_it() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    fb.unreachable().unwrap();
    assert!(
        fb.is_terminated(),
        "`unreachable` is a terminator: the guard must see it"
    );

    let ir = module.ir_text();
    assert!(ir.contains("unreachable"), "IR was:\n{ir}");
    assert_valid!(module);
}

#[test]
fn test_store_on_a_terminated_block_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let slot = fb.slot_in_entry(i64t, "slot").unwrap();
    terminate_and_spare(&ctx, &fb);

    assert!(matches!(
        fb.store_at(slot, i64t.const_zero()),
        Err(IrError::Shape {
            invariant: "instruction on an already-terminated block",
            ..
        })
    ));
}

#[test]
fn test_load_on_a_terminated_block_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let slot = fb.slot_in_entry(i64t, "slot").unwrap();
    terminate_and_spare(&ctx, &fb);

    assert!(matches!(
        fb.load_int_at(slot, "v"),
        Err(IrError::Shape {
            invariant: "instruction on an already-terminated block",
            ..
        })
    ));
}

/// One door per shared helper of the arithmetic family — `int_binary`,
/// `int_unary`, `int_cast`, `float_binary`, `float_unary`. Each of the five
/// serves a dozen public doors, so a helper outside the emission doors is a
/// dozen unguarded ops and no other test here would notice.
#[test]
fn test_the_arithmetic_family_on_a_terminated_block_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();
    let zero = i64t.const_zero();
    let one_point_oh = fb.const_float(FloatBits::B64, 1.0);
    terminate_and_spare(&ctx, &fb);

    let refusals: [(&str, IrResult<()>); 5] = [
        ("int_binary", fb.int_add(zero, zero, "s").map(drop)),
        ("int_unary", fb.int_neg(zero, "n").map(drop)),
        ("int_cast", fb.int_truncate(zero, i32t, "t").map(drop)),
        (
            "float_binary",
            fb.float_add(one_point_oh, one_point_oh, "f").map(drop),
        ),
        ("float_unary", fb.float_neg(one_point_oh, "g").map(drop)),
    ];
    for (helper, got) in refusals {
        assert!(
            matches!(
                got,
                Err(IrError::Shape {
                    invariant: "instruction on an already-terminated block",
                    ..
                })
            ),
            "{helper} must reach the guard, got {got:?}"
        );
    }
}

/// `insert_field` is the one door LLVM answers outside the vocabulary, so it
/// states the guard itself rather than riding an emission door — which is
/// exactly the shape that goes unguarded when nobody asks.
#[test]
fn test_insert_field_on_a_terminated_block_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let pair = ctx
        .types()
        .struct_of(&[i64t.into(), i64t.into()], Packing::Padded);
    let undef = pair.undef();
    terminate_and_spare(&ctx, &fb);

    assert!(matches!(
        fb.insert_field(undef, i64t.const_zero(), 0, "w"),
        Err(IrError::Shape {
            invariant: "instruction on an already-terminated block",
            ..
        })
    ));
}

/// The op a lowerer reaches for right after lowering a sub-expression that
/// diverged, which is the shape that makes the guard worth its two lines.
#[test]
fn test_call_on_a_terminated_block_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    terminate_and_spare(&ctx, &fb);

    assert!(matches!(
        fb.call(f, &crate::builder::CallArgs::new(), "c"),
        Err(IrError::Shape {
            invariant: "instruction on an already-terminated block",
            ..
        })
    ));
}

/// The guard asks where the carrier writes, not whether the block ends:
/// `call_at_top_of` writes before the first instruction, so the terminator is
/// behind it. Not a corner case — the entry block it targets is terminated for
/// the whole life of a built function, so reading `is_terminated()` alone would
/// refuse every hoist there is.
#[test]
fn test_a_hoisted_call_lands_though_the_target_block_is_terminated() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let entry = fb.insert_block().expect("the fixture positions the entry");
    let body = fb.append("body").unwrap();
    fb.br(body).unwrap();
    fb.position(body);
    fb.ret(Some(i64t.const_zero().into())).unwrap();
    assert!(
        entry.terminator().is_some(),
        "fixture precondition: the target block must be terminated"
    );

    fb.call_at_top_of(
        entry,
        f,
        &crate::builder::CallArgs::new().and(i64t.const_zero()),
        "hoisted",
    )
    .expect("a hoist writes before the first instruction, not after the terminator");

    let ir = module.ir_text();
    assert!(ir.contains("%hoisted = call"), "IR was:\n{ir}");
    assert_valid!(module);
}

/// Being detached is not the exemption — the placement is. `with_position_after`
/// lands at the parent's end when its instruction is the last one, and writing
/// there past a terminator is the same invalid IR as on the undetached path.
#[test]
fn test_a_detached_write_at_the_end_of_a_terminated_block_is_refused() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let slot = fb.slot_in_entry(i64t, "slot").unwrap();
    let ret = fb.ret(Some(i64t.const_zero().into())).unwrap();

    let refused = fb.with_position_after(ret, |inner| inner.store_at(slot, i64t.const_zero()));
    assert!(
        matches!(
            refused,
            Err(IrError::Shape {
                invariant: "instruction on an already-terminated block",
                ..
            })
        ),
        "a detached write at the end of a terminated block must be refused, got {refused:?}"
    );
}
