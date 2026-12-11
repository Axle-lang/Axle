//! CondBranch.

use crate::tests::annotate::annotation_doors::*;

/// A refused open appends no block: the function is as it was found.
#[test]
fn test_cond_branch_open_on_a_terminated_block_is_refused_and_appends_nothing() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let x = argument(f);
    let cond = is_positive(&ctx, &fb, x);
    fb.ret(Some(x.into())).expect("the block ends");

    let refused = refusal(CondBranch::open(&fb, cond, branch_labels()));

    assert!(shape_names(&refused, "already-terminated"), "{refused:?}");
    assert_eq!(f.block_count(), 1);
}

/// The arms come in the order then, else, join; the builder starts in the first,
/// moves to the second at `otherwise` and lands in the third at the close.
#[test]
fn test_cond_branch_walks_the_builder_through_then_else_and_join() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let x = argument(f);
    let cond = is_positive(&ctx, &fb, x);

    let open = CondBranch::open(&fb, cond, branch_labels()).expect("open");
    assert_eq!(block_names(f), ["entry", "yes", "no", "join"]);
    assert_eq!(current_block_name(&fb), "yes");

    let second = open.otherwise(&fb, None).expect("otherwise");
    assert_eq!(current_block_name(&fb), "no");

    second.close(&fb).expect("close");
    assert_eq!(current_block_name(&fb), "join");
    fb.ret(Some(x.into())).expect("the join returns");

    assert_valid!(module);
    let ir = module.ir_text();
    assert_eq!(ir.matches("br label %join").count(), 2, "{ir}");
}

/// The true edge enters the `then` arm: swapped, each arm runs on the other's
/// condition and the φ still verifies.
#[test]
fn test_cond_branch_sends_the_true_edge_to_the_then_arm() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let x = argument(f);
    let cond = is_positive(&ctx, &fb, x);
    CondBranch::open(&fb, cond, branch_labels())
        .expect("open")
        .otherwise(&fb, None)
        .expect("otherwise")
        .close(&fb)
        .expect("close");
    fb.ret(Some(x.into())).expect("the join returns");

    assert_valid!(module);
    let ir = module.ir_text();
    assert!(
        ir.contains("br i1 %positive, label %yes, label %no"),
        "{ir}"
    );
}

/// Each arm's value rides its own block, in arm order.
#[test]
fn test_cond_branch_seal_pairs_each_arm_value_with_its_own_block() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64_ty = ctx.types().int(IntBits::B64);
    let x = argument(f);
    let cond = is_positive(&ctx, &fb, x);
    let open = CondBranch::open(&fb, cond, branch_labels()).expect("open");
    let doubled = fb.int_add(x, x, "doubled").expect("the then work");
    let second = open
        .otherwise(&fb, Some(doubled.into()))
        .expect("otherwise");
    let negated = fb
        .int_sub(i64_ty.const_zero(), x, "negated")
        .expect("the else work");

    let joined = second
        .seal(&fb, i64_ty.into(), Some(negated.into()), "answer")
        .expect("seal");
    fb.ret(Some(joined)).expect("the join returns");

    assert_valid!(module);
    let ir = module.ir_text();
    assert!(
        ir.contains("phi i64 [ %doubled, %yes ], [ %negated, %no ]"),
        "{ir}"
    );
}

/// A value handed for an arm that returned is discarded, so the φ keeps only the
/// arm that reaches the join.
#[test]
fn test_cond_branch_seal_over_a_returning_else_arm_discards_the_value_given() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64_ty = ctx.types().int(IntBits::B64);
    let x = argument(f);
    let cond = is_positive(&ctx, &fb, x);
    let open = CondBranch::open(&fb, cond, branch_labels()).expect("open");
    let doubled = fb.int_add(x, x, "doubled").expect("the then work");
    let second = open
        .otherwise(&fb, Some(doubled.into()))
        .expect("otherwise");
    fb.ret(Some(x.into())).expect("the else arm returns");

    let joined = second
        .seal(&fb, i64_ty.into(), Some(x.into()), "answer")
        .expect("seal");
    fb.ret(Some(joined)).expect("the join returns");

    assert_valid!(module);
    let ir = module.ir_text();
    assert!(ir.contains("[ %doubled, %yes ]"), "{ir}");
    assert!(!ir.contains("%no ]"), "{ir}");
}

/// An else arm that reaches the join with nothing is refused even when the then
/// arm answered.
#[test]
fn test_cond_branch_seal_refuses_a_live_else_arm_with_no_value() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64_ty = ctx.types().int(IntBits::B64);
    let x = argument(f);
    let cond = is_positive(&ctx, &fb, x);
    let open = CondBranch::open(&fb, cond, branch_labels()).expect("open");
    let doubled = fb.int_add(x, x, "doubled").expect("the then work");
    let second = open
        .otherwise(&fb, Some(doubled.into()))
        .expect("otherwise");

    let refused = second
        .seal(&fb, i64_ty.into(), None, "answer")
        .expect_err("a live else arm owes an incoming");

    assert!(shape_names(&refused, "no value"), "{refused:?}");
}

/// A returning `then` arm leaves the join one predecessor.
#[test]
fn test_cond_branch_otherwise_over_a_returning_then_arm_branches_no_second_time() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let x = argument(f);
    let cond = is_positive(&ctx, &fb, x);
    let open = CondBranch::open(&fb, cond, branch_labels()).expect("open");
    fb.ret(Some(x.into())).expect("the then arm returns");

    open.otherwise(&fb, None)
        .expect("otherwise")
        .close(&fb)
        .expect("close");
    fb.ret(Some(x.into())).expect("the join returns");

    assert_valid!(module);
    let ir = module.ir_text();
    assert_eq!(ir.matches("br label %join").count(), 1, "{ir}");
}

/// The handed-back branch takes a profile, and it is the conditional one.
#[test]
fn test_cond_branch_branch_takes_a_weight_profile_on_the_conditional_edge() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let x = argument(f);
    let cond = is_positive(&ctx, &fb, x);
    let open = CondBranch::open(&fb, cond, branch_labels()).expect("open");
    let md = MdBuilder::new(&ctx);
    md.stamp_node(
        open.branch(),
        "prof",
        md.branch_weights(HOT_WEIGHT, COLD_WEIGHT),
    )
    .expect("the branch takes !prof");
    open.otherwise(&fb, None)
        .expect("otherwise")
        .close(&fb)
        .expect("close");
    fb.ret(Some(x.into())).expect("the join returns");

    assert_valid!(module);
    let ir = module.ir_text();
    assert!(ir.contains("label %no, !prof"), "{ir}");
    assert!(ir.contains("i32 90, i32 10"), "{ir}");
}
