//! The guard skeleton.

use crate::tests::builder::bounds_and_memory::*;

#[test]
fn test_guard_split_on_a_terminated_block_adds_no_blocks() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let bad = negative(&fb, f, "bad");
    fb.ret(Some(ctx.types().int(IntBits::B64).const_zero().into()))
        .expect("the caller terminates first");

    let refused = fb.guard_split(bad, &SPLIT);

    assert!(
        refused.is_err(),
        "a block that already ends cannot be split"
    );
    assert_eq!(
        f.block_count(),
        1,
        "a refusal changes nothing: no abort or ok block is left behind"
    );
}

#[test]
fn test_guard_split_leaves_the_builder_in_an_empty_abort_block() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let bad = negative(&fb, f, "bad");

    let split = fb
        .guard_split(bad, &SPLIT)
        .expect("open")
        .expect("a runtime condition does not fold");
    let abort = split.abort();

    assert_eq!(
        fb.insert_block(),
        Some(abort),
        "the caller fills the cold path"
    );
    assert!(abort.first_instruction().is_none(), "and it starts empty");
    assert_eq!(abort.name(), SPLIT.abort_block);
    fb.unreachable().expect("the caller ends the cold path");
    fb.resume_after_guard(split);
    fb.ret(Some(i64_param(f).into()))
        .expect("the ok path returns");
    assert_valid!(module);
}

#[test]
fn test_resume_after_guard_moves_to_the_ok_block_and_returns_the_guarding_branch() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let bad = negative(&fb, f, "bad");
    let entry = fb.entry_block(f).expect("the fixture has an entry");
    let split = fb
        .guard_split(bad, &SPLIT)
        .expect("open")
        .expect("a runtime condition does not fold");

    let branch = fb.resume_after_guard(split);

    assert_eq!(
        fb.block_of(branch),
        Some(entry),
        "the branch lives in the block that was guarded"
    );
    let resumed_in = fb.insert_block().map(Block::name);
    assert_eq!(resumed_in.as_deref(), Some(SPLIT.ok_block));
}

#[test]
fn test_guard_split_reusing_branches_to_the_shared_block_and_adds_only_an_ok_block() {
    const SECOND_OK: &str = "second.ok";
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let first_bad = negative(&fb, f, "first");
    let first = fb
        .guard_split(first_bad, &SPLIT)
        .expect("open")
        .expect("a runtime condition does not fold");
    fb.unreachable().expect("the cold path ends");
    let shared = first.abort();
    fb.resume_after_guard(first);
    let second_bad = negative(&fb, f, "second");
    let blocks_before = f.block_count();

    let second = fb
        .guard_split_reusing(second_bad, shared, SECOND_OK)
        .expect("open")
        .expect("a runtime condition does not fold");

    assert_eq!(
        second.abort(),
        shared,
        "the receipt names the block it reused"
    );
    assert_eq!(
        f.block_count(),
        blocks_before + 1,
        "only the ok block is new"
    );
    assert!(
        !fb.is_terminated(),
        "the builder continues, nothing is left to fill"
    );
    let continued_in = fb.insert_block().map(Block::name);
    assert_eq!(continued_in.as_deref(), Some(SECOND_OK));
    fb.ret(Some(i64_param(f).into()))
        .expect("the ok path returns");
    let ir = module.ir_text();
    assert!(
        ir.contains(&format!(
            "br i1 %second, label %{}, label %{SECOND_OK}",
            SPLIT.abort_block
        )),
        "the second compare branches to the first guard's abort:\n{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_guard_split_reusing_folds_a_constant_false_without_touching_the_builder() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let cold = fb.append("cold").expect("the fixture positions a function");
    let never = Cond::assume(ctx.types().bool().const_zero());
    let entry = fb.entry_block(f).expect("the fixture has an entry");

    let folded = fb
        .guard_split_reusing(never, cold, "unused.ok")
        .expect("open");

    assert!(folded.is_none(), "a guard that cannot trip guards nothing");
    assert_eq!(f.block_count(), 2, "no ok block was appended");
    assert_eq!(fb.insert_block(), Some(entry));
}
