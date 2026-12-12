//! Bulk memory.

use crate::tests::builder::bounds_and_memory::*;

#[test]
fn test_memset_states_the_requested_alignment_and_caps_one_past_the_ceiling() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i8t = ctx.types().int(IntBits::B8);
    let i64t = ctx.types().int(IntBits::B64);
    let exact = fb.alloca_in_entry(i64t, "exact").expect("an entry slot");
    let capped = fb.alloca_in_entry(i64t, "capped").expect("an entry slot");
    let size = i64t.const_bits(BULK_BYTES, SignFill::Zeroed);

    fb.memset(exact, DEST_ALIGN, i8t.const_zero(), size)
        .expect("a power of two is claimable");
    fb.memset(capped, OVER_CEILING_ALIGN, i8t.const_zero(), size)
        .expect("a power of two past the ceiling is capped, not refused");
    fb.ret(Some(i64_param(f).into())).expect("ret builds");

    let ir = module.ir_text();
    assert!(ir.contains(&format!("align {DEST_ALIGN} %exact")), "{ir}");
    assert!(
        ir.contains(&format!("align {MAX_CLAIMABLE_ALIGN} %capped")),
        "the claim is capped at the allocator ceiling:\n{ir}"
    );
    assert!(!ir.contains(&format!("align {OVER_CEILING_ALIGN}")), "{ir}");
    assert_valid!(module);
}

#[test]
fn test_memcpy_states_each_side_its_own_alignment() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let dst = fb.alloca_in_entry(i64t, "dst").expect("an entry slot");
    let src = fb.alloca_in_entry(i64t, "src").expect("an entry slot");

    fb.memcpy(
        dst,
        DEST_ALIGN,
        src,
        SRC_ALIGN,
        i64t.const_bits(BULK_BYTES, SignFill::Zeroed),
    )
    .expect("two claimable alignments");
    fb.ret(Some(i64_param(f).into())).expect("ret builds");

    let ir = module.ir_text();
    assert!(
        ir.contains(&format!(
            "ptr align {DEST_ALIGN} %dst, ptr align {SRC_ALIGN} %src"
        )),
        "the destination alignment is the first and the source's the second:\n{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_memmove_states_each_side_its_own_alignment() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let dst = fb.alloca_in_entry(i64t, "dst").expect("an entry slot");
    let src = fb.alloca_in_entry(i64t, "src").expect("an entry slot");

    fb.memmove(
        dst,
        DEST_ALIGN,
        src,
        SRC_ALIGN,
        i64t.const_bits(BULK_BYTES, SignFill::Zeroed),
    )
    .expect("two claimable alignments");
    fb.ret(Some(i64_param(f).into())).expect("ret builds");

    let ir = module.ir_text();
    assert!(
        ir.contains(&format!(
            "ptr align {DEST_ALIGN} %dst, ptr align {SRC_ALIGN} %src"
        )),
        "{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_bulk_memory_refuses_a_bad_alignment_on_either_side_emitting_nothing() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let dst = fb.alloca_in_entry(i64t, "dst").expect("an entry slot");
    let src = fb.alloca_in_entry(i64t, "src").expect("an entry slot");
    let size = i64t.const_bits(BULK_BYTES, SignFill::Zeroed);
    let before = module.ir_text();

    let refusals = [
        (
            "memcpy source",
            fb.memcpy(dst, DEST_ALIGN, src, NOT_A_POWER_OF_TWO, size)
                .is_err(),
        ),
        (
            "memcpy destination",
            fb.memcpy(dst, 0, src, SRC_ALIGN, size).is_err(),
        ),
        (
            "memmove source",
            fb.memmove(dst, DEST_ALIGN, src, 0, size).is_err(),
        ),
        (
            "memmove destination",
            fb.memmove(dst, NOT_A_POWER_OF_TWO, src, SRC_ALIGN, size)
                .is_err(),
        ),
    ];

    for (door, refused) in refusals {
        assert!(
            refused,
            "{door} with an alignment of no encoding is refused"
        );
    }
    assert_eq!(module.ir_text(), before, "a refusal changes nothing");
}

#[test]
fn test_bulk_memory_on_a_terminated_block_is_a_shape_refusal() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i8t = ctx.types().int(IntBits::B8);
    let i64t = ctx.types().int(IntBits::B64);
    let dst = fb.alloca_in_entry(i64t, "dst").expect("an entry slot");
    let src = fb.alloca_in_entry(i64t, "src").expect("an entry slot");
    let size = i64t.const_bits(BULK_BYTES, SignFill::Zeroed);
    fb.ret(Some(i64t.const_zero().into())).expect("ret builds");
    let before = module.ir_text();

    let refusals = [
        (
            "memset",
            fb.memset(dst, DEST_ALIGN, i8t.const_zero(), size).map(drop),
        ),
        (
            "memcpy",
            fb.memcpy(dst, DEST_ALIGN, src, SRC_ALIGN, size).map(drop),
        ),
        (
            "memmove",
            fb.memmove(dst, DEST_ALIGN, src, SRC_ALIGN, size).map(drop),
        ),
    ];

    for (door, got) in refusals {
        assert!(
            matches!(
                got,
                Err(IrError::Shape {
                    invariant: TERMINATED_INSTRUCTION,
                    ..
                })
            ),
            "{door} after a terminator must be refused, got {got:?}"
        );
    }
    assert_eq!(module.ir_text(), before);
}
