//! The doors that state a front end's proven alignment.
//!
//! `module.verify()` accepts any `align` operand, so these read the printed
//! instruction: the alignment it states is the whole behaviour, and the failure
//! mode is a valid load that promises more than the address delivers.

use axle_common::IntBits;

use crate::annotate::attributes::align_is_representable;
use crate::annotate::{ProvenAlignment, MAX_CLAIMABLE_ALIGN};
use crate::ir::Context;
use crate::tests::i64_fn_fixture;
use crate::widths::SignFill;

fn claim(bytes: u32) -> ProvenAlignment {
    ProvenAlignment::claim(bytes).expect("a power of two is a claimable alignment")
}

/// A proven load and store state the proven alignment, where the claim-free pair
/// states 1 — the two are asserted together so a door that ignored its argument
/// and fell back to byte alignment is caught by the contrast.
#[test]
fn test_aligned_to_states_the_proven_alignment_where_unaligned_states_one() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i32t = ctx.types().int(IntBits::B32);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let slot = fb.alloca_in_entry(i32t, "s").expect("alloca builds");
    fb.store_aligned_to(slot, i32t.const_bits(7, SignFill::Zeroed), claim(4))
        .expect("proven store builds");
    fb.store_unaligned(slot, i32t.const_bits(9, SignFill::Zeroed))
        .expect("unaligned store builds");
    fb.load_aligned_to(i32t, slot, claim(4), "proven")
        .expect("proven load builds");
    fb.load_unaligned(i32t, slot, "loose")
        .expect("unaligned load builds");
    fb.ret(Some(i64t.const_zero().into())).expect("ret builds");

    let ir = module.ir_text();
    assert!(
        ir.contains("store i32 7, ptr %s, align 4"),
        "a proven store states the proven alignment:\n{ir}"
    );
    assert!(
        ir.contains("store i32 9, ptr %s, align 1"),
        "the claim-free store keeps byte alignment:\n{ir}"
    );
    assert!(
        ir.contains("%proven = load i32, ptr %s, align 4"),
        "a proven load states the proven alignment:\n{ir}"
    );
    assert!(
        ir.contains("%loose = load i32, ptr %s, align 1"),
        "the claim-free load keeps byte alignment:\n{ir}"
    );
    assert_valid!(module);
}

/// A claim past the ceiling states the ceiling: the door cannot be made to
/// promise what no allocator delivers, because the value it takes cannot hold
/// more.
#[test]
fn test_aligned_to_never_states_more_than_the_claimable_ceiling() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let slot = fb.alloca_in_entry(i64t, "s").expect("alloca builds");
    fb.load_aligned_to(i64t, slot, claim(4096), "wide")
        .expect("proven load builds");
    fb.ret(Some(i64t.const_zero().into())).expect("ret builds");

    let ir = module.ir_text();
    assert!(
        ir.contains("%wide = load i64, ptr %s, align 16"),
        "a proof of 4096 states the ceiling, 16:\n{ir}"
    );
    assert_valid!(module);
}

/// What cannot be an alignment is refused at the claim, before any instruction
/// exists.
#[test]
fn test_claim_refuses_a_non_power_of_two() {
    assert!(ProvenAlignment::claim(0).is_err());
    assert!(ProvenAlignment::claim(12).is_err());
}

/// The exponent door is total: a power of two states itself, and one past the
/// allocator ceiling or past the shift width is capped, never overflowed.
#[test]
fn test_from_exponent_states_the_power_and_caps_at_the_ceiling() {
    assert_eq!(ProvenAlignment::from_exponent(1).bytes(), 2);
    assert_eq!(ProvenAlignment::from_exponent(4).bytes(), 16);
    assert_eq!(ProvenAlignment::from_exponent(9).bytes(), 16);
    assert_eq!(ProvenAlignment::from_exponent(u32::MAX).bytes(), 16);
}

/// The proven doors state an alignment and nothing else: alias and range
/// metadata are separate claims about the bytes, so a door that attached one
/// would assert a fact nobody proved.
#[test]
fn test_aligned_to_attaches_no_metadata() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let slot = fb.alloca_in_entry(i64t, "s").expect("alloca builds");
    fb.store_aligned_to(slot, i64t.const_bits(1, SignFill::Zeroed), claim(8))
        .expect("proven store builds");
    fb.load_aligned_to(i64t, slot, claim(8), "v")
        .expect("proven load builds");
    fb.ret(Some(i64t.const_zero().into())).expect("ret builds");

    let ir = module.ir_text();
    for line in ir
        .lines()
        .filter(|l| l.contains("load i64") || l.contains("store i64"))
    {
        assert!(
            !line.contains("!tbaa"),
            "no alias tag on a proven access: {line}"
        );
        assert!(
            !line.contains("!range"),
            "no range on a proven access: {line}"
        );
        assert!(
            !line.contains("!noundef"),
            "no noundef on a proven access: {line}"
        );
    }
    assert_valid!(module);
}

/// The alignment a proven access states is exactly what was handed, and the
/// door's remaining refusal is the opcode half inkwell owns: an instruction
/// that computes a value has no memory operand to align.
#[test]
fn test_instruction_set_alignment_states_the_proof_and_refuses_a_value_computing_opcode() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let slot = fb.alloca_in_entry(i64t, "s").expect("alloca builds");
    let loaded = fb.load(i64t, slot, "v").expect("load builds");
    let load_inst = loaded.instruction().expect("a load is an instruction");
    assert!(
        load_inst.set_alignment(claim(8)),
        "a load accepts the proven alignment"
    );

    // Both operands come from memory: two constants would fold the add into a
    // constant, and a folded value is no longer an instruction to refuse.
    let lhs = fb.load(i64t, slot, "a").expect("load builds");
    let rhs = fb.load(i64t, slot, "b").expect("load builds");
    let sum = fb.int_add(lhs, rhs, "sum").expect("add builds");
    let add_inst = sum.instruction().expect("an add is an instruction");
    assert!(
        !add_inst.set_alignment(claim(8)),
        "an add computes a value, not a location — it must be refused rather \
         than carry a memory alignment"
    );
    fb.ret(Some(sum.into())).expect("ret builds");

    let ir = module.ir_text();
    assert!(
        ir.contains("%v = load i64, ptr %s, align 8"),
        "the load must state the proven alignment:\n{ir}"
    );
    assert_valid!(module);
}

/// Every power of two up to the ceiling round-trips through the door for each
/// scalar width, and a byte access stating a wide alignment is still what was
/// handed — the door never narrows below the proof or widens above the ceiling.
#[test]
fn test_aligned_to_states_each_claimable_power_of_two_for_every_width() {
    let ctx = Context::new();
    for bits in IntBits::ALL {
        for bytes in [1u32, 2, 4, 8, 16] {
            let (module, builder, _f) = i64_fn_fixture(&ctx);
            let ty = ctx.types().int(bits);
            let i64t = ctx.types().int(IntBits::B64);
            let fb = builder.ir();
            let slot = fb.alloca_in_entry(ty, "s").expect("alloca builds");
            fb.load_aligned_to(ty, slot, claim(bytes), "v")
                .expect("proven load builds");
            fb.ret(Some(i64t.const_zero().into())).expect("ret builds");
            let ir = module.ir_text();
            assert!(
                ir.contains(&format!(
                    "%v = load i{}, ptr %s, align {bytes}",
                    bits.bits()
                )),
                "{bytes}-byte claim on i{}:\n{ir}",
                bits.bits()
            );
            assert_valid!(module);
        }
    }
}

/// Every alignment LLVM can encode is `align_is_representable`, and the first
/// power of two past the domain is not: `1 << 32` is the ceiling, so `1 << 33`
/// is out of range even though it is a power of two. The claim mints through
/// this predicate, so its domain is the domain of every `align` operand the
/// kernel can print.
#[test]
fn test_representable_align_accepts_the_domain_and_refuses_the_power_past_it() {
    assert!(align_is_representable(1));
    assert!(align_is_representable(16));
    assert!(align_is_representable(1 << 32));
    assert!(!align_is_representable(0));
    assert!(!align_is_representable(3));
    assert!(!align_is_representable(12));
    assert!(
        !align_is_representable(1 << 33),
        "a power of two past `1 << 32` is outside LLVM's encodeable domain"
    );
}

/// `claim` refuses every operand LLVM has no encoding for, each of which a
/// "is it non-zero" check would wave through: `5` and `6` a parity check would
/// accept, and `u32::MAX` is not a power of two at all. Each must come back as
/// a typed refusal rather than an `align` operand LLVM rejects at `verify()`.
#[test]
fn test_claim_refuses_every_operand_llvm_has_no_encoding_for() {
    for bad in [0u32, 3, 5, 6, 12, u32::MAX] {
        assert!(
            ProvenAlignment::claim(bad).is_err(),
            "{bad} is no `align` operand and must be refused"
        );
    }
}

/// `claim` caps every accepted proof at the allocator ceiling, including the
/// largest power of two a `u32` holds — so a caller that mis-sums a proof
/// cannot make the emitted access promise more than the storage delivers.
#[test]
fn test_claim_caps_every_accepted_proof_at_the_allocator_ceiling() {
    assert_eq!(
        ProvenAlignment::claim(64).expect("representable").bytes(),
        MAX_CLAIMABLE_ALIGN,
        "the worked ceiling case: a proof of 64 states 16"
    );
    for n in [32u32, 4096, 1 << 31] {
        assert_eq!(
            ProvenAlignment::claim(n)
                .expect("a power of two is representable")
                .bytes(),
            MAX_CLAIMABLE_ALIGN,
            "{n} is past what any allocator on these targets returns"
        );
    }
}

/// `from_exponent` is total: every `u32` is a legal exponent and none panics.
/// A shift not clamped to the type's width would overflow at `1 << 32`; a
/// result not capped would state more than any allocator returns.
#[test]
fn test_from_exponent_is_total_over_the_whole_u32_domain() {
    assert_eq!(ProvenAlignment::from_exponent(0).bytes(), 1);
    assert_eq!(ProvenAlignment::from_exponent(1).bytes(), 2);
    assert_eq!(ProvenAlignment::from_exponent(4).bytes(), 16);
    assert_eq!(
        ProvenAlignment::from_exponent(31).bytes(),
        MAX_CLAIMABLE_ALIGN,
        "an exponent at the shift width is capped, not overflowed"
    );
    assert_eq!(
        ProvenAlignment::from_exponent(u32::MAX).bytes(),
        MAX_CLAIMABLE_ALIGN
    );
}

/// The consequence the two factories' privateness buys, asserted over their
/// whole input domain: whatever reaches `claim` or `from_exponent`, the value
/// that comes out is a claimable power of two no larger than the ceiling. The
/// field is private to `attributes::align`, the type derives neither `From` nor
/// `Default`, and the crate denies `unsafe` — so over both domains there is no
/// third value to hold.
#[test]
fn test_no_input_reaches_an_alignment_outside_the_claimable_domain() {
    let claimed = [1u32, 2, 4, 8, 16, 32, 64, 1024, 1 << 31]
        .into_iter()
        .map(|bytes| {
            ProvenAlignment::claim(bytes)
                .expect("a power of two is representable")
                .bytes()
        });
    let exponentiated = (0..40u32).map(|exponent| ProvenAlignment::from_exponent(exponent).bytes());
    for bytes in exponentiated.chain(claimed) {
        assert!(
            bytes.is_power_of_two() && bytes <= MAX_CLAIMABLE_ALIGN,
            "{bytes} is outside the claimable domain both factories promise"
        );
    }
}

/// A malformed alignment is refused **before** the block is touched: the slot
/// emitted ahead of the refusal survives and a well-formed call afterwards
/// still lands. That is what separates refusing at the boundary from refusing
/// after having built half an instruction.
#[test]
fn test_bulk_memory_door_refuses_a_bad_alignment_leaving_the_block_intact() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let i8t = ctx.types().int(IntBits::B8);
    let fb = builder.ir();
    let dst = fb.alloca_in_entry(i64t, "dst").expect("alloca builds");

    assert!(
        fb.memset(
            dst,
            3,
            i8t.const_zero(),
            i64t.const_bits(8, SignFill::Zeroed)
        )
        .is_err(),
        "align 3 is no `align` operand and must be refused"
    );
    let after_refusal = module.ir_text();
    assert!(
        !after_refusal.contains("llvm.memset"),
        "a refused memset emits no call:\n{after_refusal}"
    );
    assert!(
        after_refusal.contains("%dst = alloca"),
        "the slot emitted before the refusal must survive it:\n{after_refusal}"
    );

    fb.memset(
        dst,
        8,
        i8t.const_zero(),
        i64t.const_bits(8, SignFill::Zeroed),
    )
    .expect("the door is a boundary, not a latch: a valid call after a refusal lands");
    let ir = module.ir_text();
    assert!(
        ir.contains("llvm.memset"),
        "the well-formed call must be emitted:\n{ir}"
    );
    fb.ret(Some(i64t.const_zero().into())).expect("ret builds");
    assert_valid!(module);
}
