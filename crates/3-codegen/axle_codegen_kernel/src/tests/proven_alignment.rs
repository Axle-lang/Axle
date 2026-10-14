//! The doors that state a front end's proven alignment.
//!
//! `module.verify()` accepts any `align` operand, so these read the printed
//! instruction: the alignment it states is the whole behaviour, and the failure
//! mode is a valid load that promises more than the address delivers.

use axle_common::IntBits;

use super::i64_fn_fixture;
use crate::annotate::ProvenAlignment;
use crate::ir::Context;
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
