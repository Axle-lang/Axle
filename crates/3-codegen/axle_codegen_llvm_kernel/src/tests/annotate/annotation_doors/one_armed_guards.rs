//! CondGuard and NullGuard.

use crate::tests::annotate::annotation_doors::*;

/// A refused open appends no block: the function is as it was found.
#[test]
fn test_cond_guard_open_on_a_terminated_block_is_refused_and_appends_nothing() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let x = argument(f);
    let cond = is_positive(&ctx, &fb, x);
    fb.ret(Some(x.into())).expect("the block ends");

    let refused = refusal(CondGuard::open(
        &fb,
        cond,
        GuardedEdge::WhenTrue,
        guard_labels(),
    ));

    assert!(shape_names(&refused, "already-terminated"), "{refused:?}");
    assert_eq!(f.block_count(), 1);
}

#[test]
fn test_cond_guard_open_on_an_unpositioned_builder_is_refused() {
    let ctx = Context::new();
    let builder = ctx.open_builder();
    let fb = builder.ir();

    let refused = refusal(CondGuard::open(
        &fb,
        fb.const_bool(true),
        GuardedEdge::WhenTrue,
        guard_labels(),
    ));

    assert!(matches!(refused, IrError::Shape { .. }), "{refused:?}");
}

/// The work block comes first and the join second, the builder sits in the work
/// block until the close, and the join is where it lands.
#[test]
fn test_cond_guard_appends_work_then_join_and_closes_at_the_join() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let x = argument(f);
    let cond = is_positive(&ctx, &fb, x);

    let guard = CondGuard::open(&fb, cond, GuardedEdge::WhenTrue, guard_labels()).expect("open");

    assert_eq!(block_names(f), ["entry", "work", "after"]);
    assert_eq!(current_block_name(&fb), "work");
    guard.close(&fb).expect("close");
    assert_eq!(current_block_name(&fb), "after");
}

/// The handed-back branch is the conditional one, in the block the guard opened
/// from: a profile attached anywhere else annotates the wrong instruction.
#[test]
fn test_cond_guard_branch_is_the_conditional_branch_of_the_opening_block() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let x = argument(f);
    let cond = is_positive(&ctx, &fb, x);
    let entry = fb.insert_block();

    let guard = CondGuard::open(&fb, cond, GuardedEdge::WhenTrue, guard_labels()).expect("open");

    assert!(is_conditional_branch(guard.branch()));
    assert_eq!(guard.branch().block(), entry);
    guard.close(&fb).expect("close");
}

/// The skip value belongs to the block the guard opened from, for either edge:
/// the skip path has no block of its own to name.
#[test]
fn test_cond_guard_seal_pairs_the_skip_value_with_the_opening_block() {
    for edge in [GuardedEdge::WhenTrue, GuardedEdge::WhenFalse] {
        let ctx = Context::new();
        let (module, builder, f) = i64_fn_fixture(&ctx);
        let fb = builder.ir();
        let i64_ty = ctx.types().int(IntBits::B64);
        let x = argument(f);
        let cond = is_positive(&ctx, &fb, x);
        let guard = CondGuard::open(&fb, cond, edge, guard_labels()).expect("open");
        let doubled = fb.int_add(x, x, "v").expect("the guarded work");

        let joined = guard
            .seal(
                &fb,
                i64_ty.into(),
                doubled.into(),
                i64_ty.const_zero().into(),
                "answer",
            )
            .expect("seal");
        fb.ret(Some(joined)).expect("the join returns");

        assert_valid!(module);
        let ir = module.ir_text();
        assert!(
            ir.contains("phi i64 [ %v, %work ], [ 0, %entry ]"),
            "{edge:?}:\n{ir}"
        );
    }
}

/// A guard opened inside a later block names that block on the skip edge.
#[test]
fn test_cond_guard_seal_names_the_block_it_was_opened_from_not_the_entry() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64_ty = ctx.types().int(IntBits::B64);
    let x = argument(f);
    let middle = fb.append_in(f, "middle");
    fb.br(middle).expect("into the middle block");
    fb.position(middle);
    let cond = is_positive(&ctx, &fb, x);
    let guard = CondGuard::open(&fb, cond, GuardedEdge::WhenTrue, guard_labels()).expect("open");

    let joined = guard
        .seal(
            &fb,
            i64_ty.into(),
            x.into(),
            i64_ty.const_zero().into(),
            "answer",
        )
        .expect("seal");
    fb.ret(Some(joined)).expect("the join returns");

    assert_valid!(module);
    let ir = module.ir_text();
    assert!(ir.contains("[ 0, %middle ]"), "{ir}");
    assert!(!ir.contains("[ 0, %entry ]"), "{ir}");
}

/// Both paths answering the identical value need no φ.
#[test]
fn test_cond_guard_seal_of_one_value_on_both_paths_emits_no_phi() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64_ty = ctx.types().int(IntBits::B64);
    let x = argument(f);
    let cond = is_positive(&ctx, &fb, x);
    let guard = CondGuard::open(&fb, cond, GuardedEdge::WhenTrue, guard_labels()).expect("open");

    let joined = guard
        .seal(&fb, i64_ty.into(), x.into(), x.into(), "answer")
        .expect("seal");
    fb.ret(Some(joined)).expect("the join returns");

    assert_valid!(module);
    assert!(!module.ir_text().contains("phi "), "{}", module.ir_text());
}

/// A body that returned reaches the join through no block, so only the skip edge
/// has an incoming.
#[test]
fn test_cond_guard_seal_over_a_returning_body_keeps_only_the_skip_incoming() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64_ty = ctx.types().int(IntBits::B64);
    let x = argument(f);
    let cond = is_positive(&ctx, &fb, x);
    let guard = CondGuard::open(&fb, cond, GuardedEdge::WhenTrue, guard_labels()).expect("open");
    fb.ret(Some(x.into())).expect("the body returns");

    let joined = guard
        .seal(
            &fb,
            i64_ty.into(),
            x.into(),
            i64_ty.const_zero().into(),
            "answer",
        )
        .expect("seal");
    fb.ret(Some(joined)).expect("the join returns");

    assert_valid!(module);
    let ir = module.ir_text();
    assert!(ir.contains("[ 0, %entry ]"), "{ir}");
    assert!(!ir.contains("%work ]"), "{ir}");
}

/// Two predicates join as an `i1`, each on its own edge.
#[test]
fn test_cond_guard_seal_cond_joins_two_predicates_as_one_bit() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64_ty = ctx.types().int(IntBits::B64);
    let x = argument(f);
    let cond = is_positive(&ctx, &fb, x);
    let guard = CondGuard::open(&fb, cond, GuardedEdge::WhenTrue, guard_labels()).expect("open");

    let joined = guard
        .seal_cond(&fb, fb.const_bool(true), fb.const_bool(false), "answer")
        .expect("seal");
    let widened = fb
        .int_z_extend(joined.as_int(), i64_ty, "widened")
        .expect("widen the predicate");
    fb.ret(Some(widened.into())).expect("the join returns");

    assert_valid!(module);
    let ir = module.ir_text();
    assert!(
        ir.contains("phi i1 [ true, %work ], [ false, %entry ]"),
        "{ir}"
    );
}

/// A null test skips on null: the compare is an equality, and the true edge goes
/// to the join. Inverted, the guarded work runs on exactly the null pointer.
#[test]
fn test_null_guard_skips_to_the_join_when_the_pointer_is_null() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let ptr = loaded_pointer(&ctx, &fb);

    let guard = NullGuard::open(&fb, ptr, null_labels()).expect("open");
    guard.close(&fb).expect("close");
    fb.ret(Some(argument(f).into())).expect("the join returns");

    assert_valid!(module);
    let ir = module.ir_text();
    assert!(ir.contains("%isnull = icmp eq ptr %p, null"), "{ir}");
    assert!(
        ir.contains("br i1 %isnull, label %after, label %work"),
        "{ir}"
    );
}

#[test]
fn test_null_guard_appends_work_then_join_and_closes_at_the_join() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let ptr = loaded_pointer(&ctx, &fb);

    let guard = NullGuard::open(&fb, ptr, null_labels()).expect("open");

    assert_eq!(block_names(f), ["entry", "work", "after"]);
    assert_eq!(current_block_name(&fb), "work");
    guard.close(&fb).expect("close");
    assert_eq!(current_block_name(&fb), "after");
}

/// A refused null guard emits no comparison and appends no block.
#[test]
fn test_null_guard_open_on_a_terminated_block_is_refused_and_emits_nothing() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let ptr = loaded_pointer(&ctx, &fb);
    fb.ret(Some(argument(f).into())).expect("the block ends");

    let refused = refusal(NullGuard::open(&fb, ptr, null_labels()));

    assert!(matches!(refused, IrError::Shape { .. }), "{refused:?}");
    assert_eq!(f.block_count(), 1);
    assert!(!module.ir_text().contains("isnull"));
}

/// The work answer comes first and the skip answer second, on the block the
/// guard opened from.
#[test]
fn test_null_guard_seal_pairs_the_work_answer_before_the_skip_answer() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64_ty = ctx.types().int(IntBits::B64);
    let x = argument(f);
    let ptr = loaded_pointer(&ctx, &fb);
    let guard = NullGuard::open(&fb, ptr, null_labels()).expect("open");
    let doubled = fb.int_add(x, x, "v").expect("the guarded work");

    let joined = guard
        .seal(
            &fb,
            i64_ty.into(),
            doubled.into(),
            i64_ty.const_zero().into(),
            "answer",
        )
        .expect("seal");
    fb.ret(Some(joined)).expect("the join returns");

    assert_valid!(module);
    let ir = module.ir_text();
    assert!(ir.contains("phi i64 [ %v, %work ], [ 0, %entry ]"), "{ir}");
}

#[test]
fn test_null_guard_seal_cond_joins_two_predicates_as_one_bit() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64_ty = ctx.types().int(IntBits::B64);
    let ptr = loaded_pointer(&ctx, &fb);
    let guard = NullGuard::open(&fb, ptr, null_labels()).expect("open");

    let joined = guard
        .seal_cond(&fb, fb.const_bool(true), fb.const_bool(false), "answer")
        .expect("seal");
    let widened = fb
        .int_z_extend(joined.as_int(), i64_ty, "widened")
        .expect("widen the predicate");
    fb.ret(Some(widened.into())).expect("the join returns");

    assert_valid!(module);
    let ir = module.ir_text();
    assert!(
        ir.contains("phi i1 [ true, %work ], [ false, %entry ]"),
        "{ir}"
    );
    assert_eq!(f.block_count(), 3);
}
