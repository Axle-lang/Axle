//! [`SynthFn`] coverage — that a synthesised body leaves the caller's
//! insertion point exactly where it stood.

use axle_common::IntBits;

use crate::calls::FnParams;
use crate::ir::Context;
use crate::module::Linkage;
use crate::regions::{SynthFn, SynthFnPlan};
use crate::tests::i64_fn_fixture;
use crate::widths::SignFill;

fn plan<'ctx>(ctx: &'ctx Context, name: &'static str) -> SynthFnPlan<'static, 'ctx> {
    SynthFnPlan {
        name,
        signature: FnParams::new().fn_type(ctx.types().int(IntBits::B64)),
        entry: "synth.entry",
    }
}

/// The property a hand-rolled copy loses: the caller's insertion point comes
/// back, so the instruction it emits next lands in *its* body.
///
/// Losing it produces a module that verifies and computes something else, so
/// it is asserted on where the caller's later work ended up rather than on
/// `verify()`.
#[test]
fn test_synth_fn_close_returns_the_builder_to_the_caller() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let x = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();

    let before = fb.int_add(x, x, "caller.before").expect("caller work");

    let synth = SynthFn::open(&fb, &module, plan(&ctx, "helper")).expect("open");
    fb.ret(Some(i64t.const_bits(7, SignFill::Zeroed).into()))
        .expect("the helper returns");
    synth.close(&fb);

    let after = fb
        .int_add(before, x, "caller.after")
        .expect("the caller resumes");
    fb.ret(Some(after.into())).expect("the caller returns");

    assert_valid!(module);
    let ir = module.ir_text();
    let helper_body = ir
        .split("define internal i64 @helper")
        .nth(1)
        .expect("the helper is emitted");
    assert!(
        !helper_body.contains("caller.after"),
        "the caller's later work must not land in the helper:\n{ir}"
    );
    assert!(
        ir.contains("caller.after"),
        "and it must still be emitted somewhere:\n{ir}"
    );
}

/// The helper is never externally visible: an `External` one survives
/// `globaldce`, is interposable, and collides with the same-named helper of
/// another module.
#[test]
fn test_synth_fn_carries_internal_linkage() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let synth = SynthFn::open(&fb, &module, plan(&ctx, "helper")).expect("open");
    fb.ret(Some(ctx.types().int(IntBits::B64).const_zero().into()))
        .expect("the helper returns");
    let function = synth.close(&fb);
    fb.ret(Some(ctx.types().int(IntBits::B64).const_zero().into()))
        .expect("the caller returns");

    assert_eq!(function.linkage(), Linkage::Internal);
    assert_valid!(module);
    assert!(module.ir_text().contains("define internal i64 @helper"));
}

/// The region opens the entry block and stops: everything past it is the
/// caller's, including any further block the helper's body needs.
#[test]
fn test_synth_fn_opens_only_the_entry_block() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let synth = SynthFn::open(&fb, &module, plan(&ctx, "helper")).expect("open");
    let helper = synth.function();
    let more = fb.append_in(helper, "synth.more");
    fb.br(more).expect("the body branches on");
    fb.position(more);
    fb.ret(Some(ctx.types().int(IntBits::B64).const_zero().into()))
        .expect("the helper returns");
    synth.close(&fb);
    fb.ret(Some(ctx.types().int(IntBits::B64).const_zero().into()))
        .expect("the caller returns");

    assert_eq!(
        helper.block_count(),
        2,
        "the entry the region opened, and the one the body added"
    );
    assert_valid!(module);
}

/// Opened on an unpositioned builder, the region cannot keep the promise its
/// `close` makes — there is no caller block to return to. It refuses rather
/// than opening a helper the caller would then be left inside.
#[test]
fn test_synth_fn_refuses_a_builder_in_no_block() {
    let ctx = Context::new();
    let module = ctx.open_module("m");
    let builder = ctx.open_builder();
    let fb = builder.ir();

    assert!(
        SynthFn::open(&fb, &module, plan(&ctx, "helper")).is_err(),
        "a region that restores a position needs one to restore"
    );
    assert!(
        module.function("helper").is_none(),
        "and it declares nothing on the way out"
    );
}

/// Regions nest: closing the inner one resumes the outer helper's body, and closing
/// the outer one resumes the caller. Each close answers the block it was opened in.
#[test]
fn test_synth_fn_nested_regions_return_to_each_enclosing_block_in_turn() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);

    let outer = SynthFn::open(&fb, &module, plan(&ctx, "outer")).expect("open the outer region");
    let outer_fn = outer.function();
    let inner = SynthFn::open(&fb, &module, plan(&ctx, "inner")).expect("open the inner region");
    fb.ret(Some(i64t.const_bits(1, SignFill::Zeroed).into()))
        .expect("the inner helper returns");
    inner.close(&fb);

    let resumed_in_outer = fb
        .insert_block()
        .expect("the outer body is the current block");
    assert_eq!(
        resumed_in_outer.parent(),
        Some(outer_fn),
        "closing the inner region must resume the outer helper, not the inner one"
    );

    fb.ret(Some(i64t.const_bits(2, SignFill::Zeroed).into()))
        .expect("the outer helper returns");
    outer.close(&fb);

    let resumed_in_caller = fb.insert_block().expect("the caller is the current block");
    assert_eq!(
        resumed_in_caller.parent(),
        Some(f),
        "closing the outer region must resume the caller"
    );
}

/// A plan states the helper's signature, and the helper carries it: the parameters
/// the caller declared are the parameters the symbol takes.
#[test]
fn test_synth_fn_open_declares_the_signature_the_plan_states() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let binary = SynthFnPlan {
        name: "binary",
        signature: FnParams::new().and(i64t).and(i64t).fn_type(i64t),
        entry: "synth.entry",
    };

    let synth = SynthFn::open(&fb, &module, binary).expect("open");
    let helper = synth.function();
    fb.ret(Some(i64t.const_zero().into()))
        .expect("the helper returns");
    synth.close(&fb);

    assert_eq!(
        helper.param_count(),
        2,
        "the helper takes the two parameters its plan declared"
    );
}

/// The entry block carries the label the plan names, so a reader of the IR finds the
/// region's first block under the name the lowering chose for it.
#[test]
fn test_synth_fn_names_its_entry_block_from_the_plan() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let synth = SynthFn::open(&fb, &module, plan(&ctx, "named")).expect("open");
    let helper = synth.function();
    fb.ret(Some(ctx.types().int(IntBits::B64).const_zero().into()))
        .expect("the helper returns");
    synth.close(&fb);

    let entry = helper
        .blocks()
        .next()
        .expect("the region opened an entry block");
    assert_eq!(entry.name(), "synth.entry");
}

/// Opening a second helper under a taken name declares a second symbol rather than
/// reusing the first, so both bodies exist and neither is silently replaced.
#[test]
fn test_synth_fn_reopened_under_a_taken_name_declares_a_second_symbol() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);

    for _ in 0..2 {
        let synth = SynthFn::open(&fb, &module, plan(&ctx, "helper")).expect("open");
        fb.ret(Some(i64t.const_zero().into()))
            .expect("the helper returns");
        synth.close(&fb);
    }

    let helpers = module
        .functions()
        .filter(|f| f.name().starts_with("helper"))
        .count();
    assert_eq!(helpers, 2, "two regions opened, two helper symbols");
}

/// A refused open must leave nothing behind that a later build trips over: the
/// module still verifies once a valid function is added after the refusal.
#[test]
fn test_synth_fn_refused_open_leaves_a_later_build_verifiable() {
    let ctx = Context::new();
    let module = ctx.open_module("refused");
    let builder = ctx.open_builder();
    let fb = builder.ir();

    assert!(
        SynthFn::open(&fb, &module, plan(&ctx, "helper")).is_err(),
        "a builder in no block refuses the region"
    );

    let after = module.declare_function("after", FnParams::new().fn_type_void(ctx.types()), None);
    fb.position(fb.append_in(after, "entry"));
    fb.ret(None).expect("a void return");

    assert_valid!(module);
}
