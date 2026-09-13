//! Terminator guards — one refusal test per terminator-emitting op.
//!
//! `require_open_block` is the whole distance between a lowerer that
//! forgot to check liveness and a block carrying two terminators: invalid
//! IR that still links, so only `module.verify()` would catch it much
//! later. Each op wires the guard on its own, so each needs its own
//! refusal test — a single lumped test goes green while one op's guard is
//! missing, and never says which op regressed.
//!
//! Each test also pins the `Shape` payload: the message names the refused
//! op, so a copy-pasted guard that reports `br` from `cond_br` points the
//! codegen-side diagnostic at the wrong instruction.

use axle_common::IntBits;

use super::{i64_fn_fixture, is_conditional_branch};
use crate::builder::IntCmp;
use crate::ir::{Block, Context, FnBuilder, IrError, Value};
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
