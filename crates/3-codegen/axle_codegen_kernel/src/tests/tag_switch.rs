//! [`TagSwitch`] — the `n`-way branch on a tag.
//!
//! Three properties, and each is a way a hand-rolled copy goes wrong: the
//! `switch` is emitted in the block that dominates the cases (not the last
//! one filled), every case reaches the continuation whether or not the caller
//! remembered to say so, and a case that terminated itself gets no second
//! terminator. All three are invisible in the source and reported by
//! `verify()` far from the site, which is the argument for the engine.

use super::i64_fn_fixture;
use crate::{FnBuilder, TagSwitch, TagSwitchLabels};
use inkwell::context::Context;

fn labels() -> TagSwitchLabels<'static> {
    TagSwitchLabels {
        case: "case",
        cont: "cont",
    }
}

/// The whole shape, verified by LLVM: two cases, a default, and a
/// continuation every path reaches.
#[test]
fn test_tag_switch_emits_a_verifiable_switch_over_its_arms() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let tag = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let default_bb = fb.append_in(f, "default");
    let mut sw = TagSwitch::open(&fb, tag, labels()).expect("open in the entry block");
    for k in 0..2u64 {
        sw.arm(&fb, i64t.const_int(k, false)).expect("arm");
        fb.int_add(tag, i64t.const_int(k, false), "work")
            .expect("emit the case's work");
    }
    let cont = sw.cont();
    sw.close(&fb, default_bb).expect("close");

    // The default is the caller's: it decides what an unmatched tag means.
    fb.position(default_bb);
    fb.ret(Some(&i64t.const_zero())).expect("default returns");
    // `close` left the builder at the continuation, and the default's `ret`
    // above moved it; come back and terminate it so the function is complete.
    fb.position(cont);
    fb.ret(Some(&i64t.const_zero()))
        .expect("the continuation returns");

    module.verify().expect("the emitted switch must verify");
    let ir = module.print_to_string().to_string();
    assert!(ir.contains("switch i64"), "a switch must be emitted:\n{ir}");
    assert!(
        ir.contains("case.0") && ir.contains("case.1"),
        "each arm names its own block:\n{ir}"
    );
}

/// The property a hand-rolled copy loses first: the `switch` belongs to the
/// block the builder sat in when the region opened, not to the last case
/// filled. Emitted from the wrong block it dominates nothing, and the cases
/// become unreachable — which `verify()` reports as a malformed function
/// rather than as a wrong branch.
#[test]
fn test_tag_switch_emits_the_switch_in_the_block_it_opened_from() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let tag = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let default_bb = fb.append_in(f, "default");
    let mut sw = TagSwitch::open(&fb, tag, labels()).expect("open");
    sw.arm(&fb, i64t.const_zero()).expect("arm");
    let cont = sw.cont();
    sw.close(&fb, default_bb).expect("close");
    fb.position(default_bb);
    fb.ret(Some(&i64t.const_zero())).expect("default returns");
    // `close` left the builder at the continuation, and the default's `ret`
    // above moved it; come back and terminate it so the function is complete.
    fb.position(cont);
    fb.ret(Some(&i64t.const_zero()))
        .expect("the continuation returns");

    let ir = module.print_to_string().to_string();
    let entry = ir
        .split("entry:")
        .nth(1)
        .and_then(|rest| rest.split("\n\n").next())
        .expect("the entry block is printed");
    assert!(
        entry.contains("switch"),
        "the switch must terminate the entry block, not a case:\n{ir}"
    );
}

/// A case that returns has its terminator; the engine must not add a second
/// one. LLVM refuses a block with two terminators, so this is the difference
/// between a module that verifies and one that does not.
#[test]
fn test_tag_switch_leaves_a_self_terminated_case_alone() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let tag = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let default_bb = fb.append_in(f, "default");
    let mut sw = TagSwitch::open(&fb, tag, labels()).expect("open");
    sw.arm(&fb, i64t.const_zero()).expect("arm");
    fb.ret(Some(&i64t.const_int(7, false)))
        .expect("the case returns on its own");
    sw.arm(&fb, i64t.const_int(1, false))
        .expect("the next arm opens after a terminated one");
    let cont = sw.cont();
    sw.close(&fb, default_bb).expect("close");
    fb.position(default_bb);
    fb.ret(Some(&i64t.const_zero())).expect("default returns");
    // `close` left the builder at the continuation, and the default's `ret`
    // above moved it; come back and terminate it so the function is complete.
    fb.position(cont);
    fb.ret(Some(&i64t.const_zero()))
        .expect("the continuation returns");

    module
        .verify()
        .expect("a self-terminated case must not receive a second terminator");
}

/// An empty region is still a well-formed one: no arm means every tag takes
/// the default, and the continuation is still reachable for the code after it.
#[test]
fn test_tag_switch_with_no_arm_sends_every_tag_to_the_default() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let tag = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let default_bb = fb.append_in(f, "default");
    let sw = TagSwitch::open(&fb, tag, labels()).expect("open");
    let cont = sw.cont();
    sw.close(&fb, default_bb).expect("close with no arm");
    fb.position(default_bb);
    fb.ret(Some(&i64t.const_zero())).expect("default returns");
    // `close` left the builder at the continuation, and the default's `ret`
    // above moved it; come back and terminate it so the function is complete.
    fb.position(cont);
    fb.ret(Some(&i64t.const_zero()))
        .expect("the continuation returns");

    module.verify().expect("an armless switch must verify");
}
