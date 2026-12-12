//! Shapes the switch, the bulk copy and the lane door produce at their edges: a
//! switch with no case arms is still one switch, each arm is named in the text,
//! a copy of zero bytes is still a copy call, and a one-lane vector keeps the
//! lane it was written to. Each is a shape sema can hand the builder, and the
//! printed text is what the back end reads.

use axle_common::IntBits;

use crate::ir::Context;
use crate::tests::builder::operators::arith_ops::occurrences;
use crate::tests::i64_fn_fixture;
use crate::widths::SignFill;

/// Case tags the switch test prints, chosen so each is unambiguous in the text.
const FIRST_TAG: i64 = 4;
const SECOND_TAG: i64 = 9;
/// Alignment the copy claims for both operands: a power of two inside the
/// claimable range.
const COPY_ALIGN_BYTES: u32 = 8;
const LANE_VALUE: u64 = 7;

#[test]
fn test_switch_with_no_arms_emits_one_switch_to_its_default() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let value = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .expect("the parameter is an integer");
    let done = fb.append("done").expect("the fixture positions a function");

    fb.switch(value, done, &[])
        .expect("a switch with only a default is valid IR");
    fb.position(done);
    fb.ret(Some(value.into()))
        .expect("the default block takes its return");

    let ir = module.ir_text();
    assert_eq!(
        occurrences(&ir, "switch "),
        1,
        "one switch instruction, and no branch standing in for it:\n{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_switch_arms_each_name_their_case_and_their_block() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let value = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .expect("the parameter is an integer");
    let first = fb
        .append("first")
        .expect("the fixture positions a function");
    let second = fb
        .append("second")
        .expect("the fixture positions a function");
    let done = fb.append("done").expect("the fixture positions a function");
    let arms = [
        (fb.const_i64(FIRST_TAG), first),
        (fb.const_i64(SECOND_TAG), second),
    ];

    fb.switch(value, done, &arms)
        .expect("two arms on an i64 switch are valid IR");
    for block in [first, second, done] {
        fb.position(block);
        fb.ret(Some(value.into()))
            .expect("each target block takes its return");
    }

    let ir = module.ir_text();
    assert_eq!(
        occurrences(&ir, "i64 4, label %first"),
        1,
        "the first arm names its tag and block:\n{ir}"
    );
    assert_eq!(
        occurrences(&ir, "i64 9, label %second"),
        1,
        "the second arm names its tag and block:\n{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_memcpy_of_zero_bytes_still_emits_the_copy_call() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let value = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .expect("the parameter is an integer");
    let src = fb.alloca_in_entry(i64t, "src").expect("an entry slot");
    let dst = fb.alloca_in_entry(i64t, "dst").expect("an entry slot");

    fb.memcpy(
        dst,
        COPY_ALIGN_BYTES,
        src,
        COPY_ALIGN_BYTES,
        fb.const_u64(0),
    )
    .expect("a zero-length copy is a valid intrinsic call");
    fb.ret(Some(value.into()))
        .expect("the entry block takes its return");

    let ir = module.ir_text();
    assert_eq!(
        occurrences(&ir, "call void @llvm.memcpy"),
        1,
        "the zero-length copy is still emitted as a call:\n{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_single_lane_vector_keeps_the_lane_it_was_written_to() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let fb = builder.ir();
    let lane_type = ctx.types().vector(i32t, 1).expect("i32 has lanes");
    assert_eq!(
        lane_type.lanes(),
        1,
        "the vector carries the one lane asked for"
    );

    let index = fb.const_bits(i32t, 0, SignFill::Zeroed);
    let seven = fb.const_bits(i32t, LANE_VALUE, SignFill::Zeroed);
    let written = fb
        .insert_element(lane_type.const_zero(), seven, index, "v")
        .expect("writing a lane of the matching kind builds");
    let read = fb
        .extract_element(written, index, "e")
        .expect("reading the lane back builds")
        .as_int()
        .expect("a lane of i32 is an integer");
    assert_eq!(read.zero_extended(), Some(LANE_VALUE));
}
