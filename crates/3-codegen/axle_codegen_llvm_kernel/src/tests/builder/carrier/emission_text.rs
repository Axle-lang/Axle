//! Two properties only a text comparison can hold: the printed IR *says what
//! it should*, and it says it the same way twice.
//!
//! `module.verify()` accepts a `!range` whose endpoints name a different width,
//! and it accepts the same module built by two runs that disagree about a
//! symbol name or a metadata node's identity — so neither property is visible
//! in the verifier's verdict. The first test reads the alignment and the range
//! interval a real emission prints; the second asserts that emitting one
//! sequence twice, in two independent contexts, yields one text — no counter
//! outliving a module, no `HashMap` iteration order leaking into a printed
//! node.

use std::num::NonZeroU32;

use axle_common::IntBits;

use crate::annotate::{MdBuilder, ProvenAlignment};
use crate::calls::FnParams;
use crate::ir::Context;
use crate::widths::SignFill;

/// Build a small function carrying a proven-aligned store, an unaligned load
/// with `!range`, and the arithmetic between them, and return the printed
/// module — the fixture both tests below read.
fn emission_text() -> String {
    let ctx = Context::new();
    let module = ctx.open_module("emission");
    let builder = ctx.open_builder();
    let i32t = ctx.types().int(IntBits::B32);
    let f = module.declare_function("f", FnParams::new().and(i32t).fn_type(i32t), None);
    let fb = builder.ir();
    fb.position(fb.append_in(f, "entry"));

    let slot = fb.alloca_in_entry(i32t, "s").expect("alloca builds");
    let p = f
        .param(0)
        .expect("f takes one i32")
        .as_int()
        .expect("an i32");
    fb.store(slot, p).expect("plain store builds");
    fb.store_aligned_to(
        slot,
        i32t.const_bits(3, SignFill::Zeroed),
        ProvenAlignment::claim(4).expect("4 is representable"),
    )
    .expect("proven store builds");
    let loaded = fb
        .load_unaligned(i32t, slot, "v")
        .expect("unaligned load builds");

    let md = MdBuilder::new(&ctx);
    let width = NonZeroU32::new(IntBits::B32.bits()).expect("a non-zero width");
    let range = [
        md.int_operand_of_width(width, 0).expect("an i32 endpoint"),
        md.int_operand_of_width(width, 255)
            .expect("an i32 endpoint"),
    ];
    let load_inst = loaded.instruction().expect("a load is an instruction");
    md.stamp(load_inst, "range", &range)
        .expect("the range stamp lands on the load");

    let sum = fb.int_add(loaded, p, "sum").expect("add builds");
    fb.ret(Some(sum.into())).expect("ret builds");

    let out = module.ir_text();
    assert!(
        module.verify().is_ok(),
        "the fixture must be valid IR:\n{out}"
    );
    out
}

/// The emitted text states the proven alignment on the store and the interval
/// on the load — read from the printed line, which is the only place `align 4`
/// and `!range` become visible.
#[test]
fn test_emitted_text_states_the_proven_alignment_and_the_range_interval() {
    let ir = emission_text();
    assert!(
        ir.contains("store i32 3, ptr %s, align 4"),
        "a proven store states its alignment:\n{ir}"
    );
    assert!(
        ir.contains("!range"),
        "the load must carry the range attachment:\n{ir}"
    );
    assert!(
        ir.contains("!{i32 0, i32 255}"),
        "the range endpoints must print at the loaded type's width:\n{ir}"
    );
}

/// The same sequence, emitted twice in two independent contexts, is one text.
/// A diff here is a symbol counter, a name generator or a metadata node whose
/// identity came from somewhere other than its content.
#[test]
fn test_the_same_sequence_emitted_twice_is_the_same_text() {
    let first = emission_text();
    let second = emission_text();
    assert_eq!(
        first, second,
        "two emissions of one sequence must print the same IR"
    );
}
