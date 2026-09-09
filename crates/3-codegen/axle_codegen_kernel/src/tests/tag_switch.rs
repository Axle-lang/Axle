//! [`TagSwitch`] — the `n`-way branch on a tag.
//!
//! Three properties, and each is a way a hand-rolled copy goes wrong: the
//! `switch` is emitted in the block that dominates the cases (not the last
//! one filled), every case reaches the continuation whether or not the caller
//! remembered to say so, and a case that terminated itself gets no second
//! terminator. All three are invisible in the source and reported by
//! `verify()` far from the site, which is the argument for the engine.

use super::i64_fn_fixture;
use crate::builder::IntCmp;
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

/// A case body that opens control flow of its own is sealed from the block it
/// **ends** in, not from the block the arm appended.
///
/// This is the shape `drop_enum` takes: each variant's release runs behind a
/// null guard, so the body branches away from the arm block and lands in a
/// merge. Sealing the arm block would put a second terminator there and leave
/// the merge open — two malformed blocks from one mistake, and `verify()`
/// names neither the arm nor the engine.
#[test]
fn test_tag_switch_seals_a_case_from_the_block_its_body_ends_in() {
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
    sw.arm(&fb, i64t.const_zero()).expect("arm");

    // The case body's own two-way branch, ending somewhere other than the arm.
    let then_bb = fb.append_in(f, "case.then");
    let merge_bb = fb.append_in(f, "case.merge");
    let cond = fb
        .int_compare(IntCmp::Eq, tag, i64t.const_zero(), "is_zero")
        .expect("the guard's compare");
    fb.cond_br(cond, then_bb, merge_bb).expect("the guard");
    fb.position(then_bb);
    fb.br(merge_bb).expect("the guarded arm rejoins");
    fb.position(merge_bb);

    let cont = sw.cont();
    sw.close(&fb, default_bb).expect("close");

    fb.position(default_bb);
    fb.ret(Some(&i64t.const_zero())).expect("default returns");
    fb.position(cont);
    fb.ret(Some(&i64t.const_zero()))
        .expect("the continuation returns");

    module
        .verify()
        .expect("a case with nested control flow must still verify");
    let ir = module.print_to_string().to_string();
    assert!(
        ir.contains("case.merge:") && ir.contains("br label %cont"),
        "the block the body ends in is the one branched to the continuation:\n{ir}"
    );
}

/// Closing over an entry block the caller already terminated is refused.
///
/// The `switch` belongs to the block the region opened from. If that block
/// ended in the meantime there is nowhere left to put it, and appending after
/// a terminator is invalid IR `verify()` reports far from here. The refusal is
/// typed and happens at `close`.
#[test]
fn test_tag_switch_refuses_to_close_over_a_terminated_entry_block() {
    let ctx = Context::create();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    let tag = f
        .get_nth_param(0)
        .expect("the fixture takes one i64")
        .into_int_value();

    let default_bb = fb.append_in(f, "default");
    let entry = fb.insert_block().expect("the fixture positions an entry");
    let mut sw = TagSwitch::open(&fb, tag, labels()).expect("open in the entry block");
    sw.arm(&fb, i64t.const_zero()).expect("arm");

    // The caller goes back and ends the entry block itself — the mistake.
    fb.position(entry);
    fb.ret(Some(&i64t.const_zero()))
        .expect("the entry terminates itself");
    fb.position(sw.cont());

    sw.close(&fb, default_bb)
        .expect_err("a switch cannot be emitted into a block that already ended");
}
