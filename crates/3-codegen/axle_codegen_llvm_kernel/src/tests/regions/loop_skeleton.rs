//! [`LoopSkeleton`] coverage — the order the blocks are appended in, the
//! optional update block, and the refusal that appends nothing.

use axle_common::IntBits;

use crate::ir::Context;
use crate::regions::{LoopSkeleton, LoopSkeletonLabels};
use crate::tests::i64_fn_fixture;

fn labels(update: Option<&'static str>) -> LoopSkeletonLabels<'static> {
    LoopSkeletonLabels {
        header: "loop.head",
        body: "loop.body",
        update,
        exit: "loop.exit",
    }
}

/// The dumped IR lists blocks in append order, so this is the order a reader of
/// the IR sees: header, body, update, exit.
#[test]
fn test_loop_skeleton_appends_header_body_update_exit_in_source_order() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);

    let skeleton = LoopSkeleton::open(&fb, labels(Some("loop.update"))).expect("open");
    assert!(
        skeleton.update.is_some(),
        "the labels named an update block"
    );
    fb.br(skeleton.header).expect("preheader enters the header");
    fb.position(skeleton.header);
    fb.br(skeleton.body).expect("header");
    fb.position(skeleton.body);
    fb.br(skeleton.exit).expect("body leaves");
    fb.position(skeleton.update.expect("update"));
    fb.br(skeleton.header).expect("update");
    fb.position(skeleton.exit);
    fb.ret(Some(i64t.const_zero().into())).expect("exit");

    assert_valid!(module);
    let ir = module.ir_text();
    let position = |label: &str| {
        ir.find(&format!("{label}:"))
            .unwrap_or_else(|| panic!("`{label}` missing from:\n{ir}"))
    };
    assert!(
        position("loop.head") < position("loop.body")
            && position("loop.body") < position("loop.update")
            && position("loop.update") < position("loop.exit"),
        "blocks keep source order:\n{ir}"
    );
}

/// No label for the update block means no block: a loop without an update
/// expression pays no empty block and branch.
#[test]
fn test_loop_skeleton_without_update_label_appends_three_blocks() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let before = f.block_count();

    let skeleton = LoopSkeleton::open(&fb, labels(None)).expect("open");

    assert!(skeleton.update.is_none());
    assert_eq!(f.block_count(), before + 3);
}

/// A refused open leaves the function as it found it: the refusal comes before
/// the first block is appended.
#[test]
fn test_loop_skeleton_refuses_a_terminated_block_and_appends_nothing() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    fb.ret(Some(i64t.const_zero().into()))
        .expect("the entry block ends");
    let before = f.block_count();

    let refused = LoopSkeleton::open(&fb, labels(Some("loop.update")));

    assert!(refused.is_err(), "an open on a terminated block is refused");
    assert_eq!(f.block_count(), before, "a refusal changes nothing");
}
