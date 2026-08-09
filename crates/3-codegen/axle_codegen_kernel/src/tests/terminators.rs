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

use super::i64_fn_fixture;
use crate::{FnBuilder, IrError};
use inkwell::basic_block::BasicBlock;
use inkwell::context::Context;

/// Cap the entry block with `ret` and hand back a spare block a second
/// terminator can target.
fn terminate_and_spare<'ctx>(ctx: &'ctx Context, fb: &FnBuilder<'ctx, '_>) -> BasicBlock<'ctx> {
    let spare = fb.append("spare").unwrap();
    fb.ret(Some(&ctx.i64_type().const_zero())).unwrap();
    assert!(
        fb.is_terminated(),
        "fixture precondition: the block must be terminated"
    );
    spare
}

#[test]
fn test_br_on_a_terminated_block_is_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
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
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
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
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let _spare = terminate_and_spare(&ctx, &fb);

    assert!(matches!(
        fb.ret(Some(&ctx.i64_type().const_zero())),
        Err(IrError::Shape {
            invariant: "ret on an already-terminated block",
            ..
        })
    ));
}

#[test]
fn test_ret_void_on_a_terminated_block_is_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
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
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);
    let spare = terminate_and_spare(&ctx, &fb);

    assert!(matches!(
        fb.switch(
            i64t.const_zero(),
            spare,
            &[(i64t.const_int(1, false), spare)]
        ),
        Err(IrError::Shape {
            invariant: "switch on an already-terminated block",
            ..
        })
    ));
}

#[test]
fn test_unreachable_on_a_terminated_block_is_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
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
    let ctx = Context::create();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let next = fb.append("next").unwrap();
    fb.ret(Some(&i64t.const_zero())).unwrap();
    assert!(fb.is_terminated(), "entry is terminated");

    // Repositioning must clear the guard: a `Cell<bool>` implementation would
    // stay latched here and refuse every subsequent block's first terminator,
    // silently leaving whole functions unterminated.
    fb.position(next);
    assert!(
        !fb.is_terminated(),
        "a freshly-positioned block carries no terminator"
    );
    fb.ret(Some(&i64t.const_int(1, false))).unwrap();

    assert_valid!(module);
}

#[test]
fn test_br_on_an_open_block_emits_the_branch_and_latches_the_guard() {
    let ctx = Context::create();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let dst = fb.append("dst").unwrap();
    let inst = fb.br(dst).unwrap();
    assert_eq!(
        inst.get_num_operands(),
        1,
        "an unconditional branch carries exactly its destination"
    );
    assert!(
        fb.is_terminated(),
        "br must terminate the block it lands in"
    );

    fb.position(dst);
    fb.ret(Some(&i64t.const_zero())).unwrap();
    assert_valid!(module);
}

#[test]
fn test_cond_br_on_an_open_block_emits_both_edges() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let then_bb = fb.append("then").unwrap();
    let else_bb = fb.append("else").unwrap();
    let p = f.get_nth_param(0).unwrap().into_int_value();
    let cond = fb
        .int_compare(inkwell::IntPredicate::NE, p, i64t.const_zero(), "c")
        .unwrap();
    fb.cond_br(cond, then_bb, else_bb).unwrap();

    for (bb, v) in [(then_bb, 1), (else_bb, 2)] {
        fb.position(bb);
        fb.ret(Some(&i64t.const_int(v, false))).unwrap();
    }

    let ir = module.print_to_string().to_string();
    assert!(
        ir.contains("br i1") && ir.contains("label %then") && ir.contains("label %else"),
        "both successors must reach the IR in the order given — IR was:\n{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_unreachable_on_an_open_block_caps_it() {
    let ctx = Context::create();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    fb.unreachable().unwrap();
    assert!(
        fb.is_terminated(),
        "`unreachable` is a terminator: the guard must see it"
    );

    let ir = module.print_to_string().to_string();
    assert!(ir.contains("unreachable"), "IR was:\n{ir}");
    assert_valid!(module);
}
