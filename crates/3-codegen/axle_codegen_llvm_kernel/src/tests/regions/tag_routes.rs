//! [`TagRoutes`] — the `n`-way branch to blocks the caller holds.

use axle_common::IntBits;

use crate::ir::Context;
use crate::regions::TagRoutes;
use crate::tests::i64_fn_fixture;
use crate::widths::SignFill;

/// Two tags may share a target, and a tag filed again keeps its first one: LLVM
/// refuses a `switch` that names a value twice.
#[test]
fn test_tag_routes_share_a_target_and_keep_the_first_of_a_repeated_tag() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let constant = |value: u64| i64t.const_bits(value, SignFill::Zeroed);
    let tag = f
        .param(0)
        .and_then(|param| param.as_int())
        .expect("the fixture takes one i64");

    let [first, second, otherwise] = ["first", "second", "otherwise"].map(|n| fb.append_in(f, n));
    let mut routes = TagRoutes::on(tag);
    for (value, target) in [(3, first), (5, first), (3, second), (7, second)] {
        routes.route_unless_taken(constant(value), target);
    }
    routes.close(&fb, otherwise).expect("close");
    for block in [first, second, otherwise] {
        fb.position(block);
        fb.ret(Some(constant(0).into())).expect("ret");
    }

    module.verify().expect("one case per value");
    let ir = module.ir_text();
    let cases = [
        "i64 3, label %first",
        "i64 5, label %first",
        "i64 7, label %second",
    ];
    for case in cases {
        assert!(ir.contains(case), "missing `{case}`:\n{ir}");
    }
    assert!(!ir.contains("i64 3, label %second"), "{ir}");
}

/// A constant of another width than the tag is refused before LLVM sees it.
#[test]
fn test_tag_routes_refuse_a_constant_of_another_width() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let tag = ctx.types().int(IntBits::B64).const_zero();
    let target = fb.append_in(f, "target");
    let mut routes = TagRoutes::on(tag);
    routes.route_unless_taken(ctx.types().int(IntBits::B32).const_zero(), target);
    assert!(routes.close(&fb, target).is_err());
}
