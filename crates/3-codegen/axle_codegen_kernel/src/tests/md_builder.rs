//! [`MdBuilder`] — the operand widths, which LLVM reads and never reports.
//!
//! A stamp that names the wrong kind is caught the moment anything reads the
//! metadata back. A stamp whose *operand* is the wrong width is not: LLVM
//! attaches it, the module verifies, and the consumer either reads a different
//! number or skips the property as unrecognised. So the assertions here are on
//! the printed operand, which is the only place the width becomes visible.

use std::num::NonZeroU32;

use axle_common::{IntBits, IntKind};

use crate::annotate::{MdBuilder, MdOperand};
use crate::calls::FnParams;
use crate::ir::Context;
use crate::widths::SignFill;

/// Build a function with one `add`, stamp `kind` with `operands` on it, and
/// return the printed module.
fn stamp_on_an_add(ctx: &Context, kind: &str) -> String {
    let module = ctx.open_module("md_builder");
    let builder = ctx.open_builder();
    let i32_ty = ctx.types().int(IntBits::B32);
    let f = module.declare_function("add1", FnParams::new().and(i32_ty).fn_type(i32_ty), None);
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    let a = f.param(0).expect("p0").as_int().unwrap();
    let sum = ir
        .int_add(a, i32_ty.const_bits(1, SignFill::Zeroed), "sum")
        .expect("add");
    let inst = sum.instruction().expect("an add is an instruction");

    let md = MdBuilder::new(ctx);
    let operands = build_operands(md, kind);
    md.stamp(inst, kind, &operands).expect("attach");
    ir.ret(Some(sum.into())).expect("ret");
    assert!(
        module.verify().is_ok(),
        "a stamped module must verify:\n{}",
        module.ir_text()
    );
    module.ir_text()
}

/// The operand list each probed kind carries, chosen so every operand builder
/// on [`MdBuilder`] is exercised by one of the tests below.
fn build_operands<'ctx>(md: MdBuilder<'ctx>, kind: &str) -> Vec<MdOperand<'ctx>> {
    match kind {
        "axle.probe.bytes" => vec![md.int_operand(IntKind::I64, 8)],
        "axle.probe.count" => vec![md.int_operand(IntKind::I32, 4)],
        "axle.probe.flag" => vec![md.string("enable"), md.flag(true)],
        "axle.probe.width" => vec![md
            .int_operand_of_width(NonZeroU32::new(8).expect("8 is not zero"), 3)
            .expect("LLVM holds an 8-bit integer")],
        _ => vec![],
    }
}

/// A byte count is `i64` whatever the annotated instruction holds. The `add`
/// under it is an `i32`, so an operand that took its width from the value
/// would print `i32 8` and every consumer reading a size would read a
/// different field.
#[test]
fn test_int_operand_i64_prints_at_the_named_width_not_the_instruction_s() {
    let ctx = Context::new();
    let ir = stamp_on_an_add(&ctx, "axle.probe.bytes");
    assert!(
        ir.contains("!{i64 8}"),
        "a byte count must print as i64; got:\n{ir}"
    );
}

/// A loop hint's count is `i32`, and the kind is what says so — the same door
/// answers both widths, from the argument alone.
#[test]
fn test_int_operand_i32_prints_at_the_named_width() {
    let ctx = Context::new();
    let ir = stamp_on_an_add(&ctx, "axle.probe.count");
    assert!(
        ir.contains("!{i32 4}"),
        "a hint count must print as i32; got:\n{ir}"
    );
}

/// A flag is `i1`. LLVM's loop-hint reader wants the bit; an `i8` operand is
/// not a near miss but a property it skips, so the width is the whole content
/// of the assertion.
#[test]
fn test_flag_prints_as_i1_beside_its_name() {
    let ctx = Context::new();
    let ir = stamp_on_an_add(&ctx, "axle.probe.flag");
    assert!(
        ir.contains("i1 true"),
        "a hint flag must print as i1; got:\n{ir}"
    );
    assert!(
        ir.contains("!\"enable\""),
        "the property name must ride beside the flag; got:\n{ir}"
    );
}

/// The explicit-width door takes a width no `IntKind` names — `!range`'s
/// endpoints are read at the loaded type's width, which can be any of them.
#[test]
fn test_int_operand_of_width_prints_at_the_width_asked_for() {
    let ctx = Context::new();
    let ir = stamp_on_an_add(&ctx, "axle.probe.width");
    assert!(
        ir.contains("!{i8 3}"),
        "an explicit-width operand must print at that width; got:\n{ir}"
    );
}

/// A width LLVM holds no integer type for is refused rather than silently
/// narrowed — the caller keeps the choice of dropping the hint.
#[test]
fn test_int_operand_of_width_past_llvms_ceiling_is_refused() {
    let ctx = Context::new();
    let md = MdBuilder::new(&ctx);
    // Past LLVM's `1 << 23` ceiling on integer widths.
    let too_wide = NonZeroU32::new(1 << 24).expect("not zero");
    assert!(
        md.int_operand_of_width(too_wide, 1).is_none(),
        "a width LLVM cannot hold must come back as None"
    );
}

/// The node and the kind travel together through one call, so the pairing a
/// caller could get wrong when it built them apart is not expressible. The
/// assertion is that both halves land: the kind names the attachment and the
/// operand is the one that was handed over.
#[test]
fn test_stamp_attaches_the_node_under_the_kind_it_was_given() {
    let ctx = Context::new();
    let ir = stamp_on_an_add(&ctx, "axle.probe.bytes");
    assert!(
        ir.contains("!axle.probe.bytes"),
        "the instruction must carry the named kind; got:\n{ir}"
    );
}

/// The LLVM kind a type claim rides on is the back end's to name, so the tests
/// name their own: what is under test is the door, not the spelling.
const PROBE_TYPE_KIND: &str = "axle.probe.bytes_type";

/// The door refuses the one stamp the assembled IR cannot survive: an alias
/// tag on an access that has just stated it knows nothing about its address.
///
/// Both halves, because either alone passes on a wrong door. The plain store
/// takes the tag — otherwise the rule has been written as "no tags", which
/// costs every program that never touches a raw pointer — and the unaligned
/// one is refused with the instruction in the message, which is what points a
/// reader at the site that decided the access promises nothing.
#[test]
fn test_stamp_refuses_an_alias_tag_on_an_access_that_states_byte_alignment() {
    let ctx = Context::new();
    let module = ctx.open_module("tbaa_door");
    let builder = ctx.open_builder();
    let i32_ty = ctx.types().int(IntBits::B32);
    let f = module.declare_function("w", FnParams::new().fn_type(i32_ty), None);
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));

    let slot = ir.alloca_in_entry(i32_ty, "s").expect("alloca builds");
    let plain = ir
        .store(slot, i32_ty.const_zero())
        .expect("plain store builds");
    let loose = ir
        .store_unaligned(slot, i32_ty.const_bits(7, SignFill::Zeroed))
        .expect("unaligned store builds");
    ir.ret(Some(i32_ty.const_zero().into()))
        .expect("ret builds");

    let md = MdBuilder::new(&ctx);
    let tag = md.node(&[md.string("axle.probe.leaf")]);
    md.stamp_bytes_type(plain, PROBE_TYPE_KIND, tag)
        .expect("an access at its natural alignment may state what it holds");

    let refused = md
        .stamp_bytes_type(loose, PROBE_TYPE_KIND, tag)
        .expect_err("an access at byte alignment may not state what it holds");
    let message = format!("{refused:?}");
    assert!(
        message.contains("align 1") || message.contains("store i32"),
        "the refusal must name the instruction it is about, or a reader has \
         nowhere to go from it: {message}"
    );
}

/// The load half of the same refusal.
///
/// Its own test because the two opcodes reach the moved value differently — a
/// store's is its first operand, a load's is the instruction itself — so a
/// reading that answered for one and not the other would leave every
/// reinterpreting *read* free to state what its bytes hold, with the store
/// test still green.
#[test]
fn test_stamp_refuses_an_alias_tag_on_a_load_that_states_byte_alignment() {
    let ctx = Context::new();
    let module = ctx.open_module("tbaa_door_load");
    let builder = ctx.open_builder();
    let i32_ty = ctx.types().int(IntBits::B32);
    let f = module.declare_function("r", FnParams::new().fn_type(i32_ty), None);
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));

    let slot = ir.alloca_in_entry(i32_ty, "s").expect("alloca builds");
    ir.store(slot, i32_ty.const_zero()).expect("store builds");
    let natural = ir.load(i32_ty, slot, "nat").expect("plain load builds");
    let loose = ir
        .load_unaligned(i32_ty, slot, "loose")
        .expect("unaligned load builds");
    let sum = ir.int_add(natural, loose, "out").expect("add builds");
    ir.ret(Some(sum.into())).expect("ret builds");

    let md = MdBuilder::new(&ctx);
    let tag = md.node(&[md.string("axle.probe.leaf")]);
    md.stamp_bytes_type(
        natural.instruction().expect("a load is an instruction"),
        PROBE_TYPE_KIND,
        tag,
    )
    .expect("a load at its natural alignment may state what it holds");

    md.stamp_bytes_type(
        loose.instruction().expect("a load is an instruction"),
        PROBE_TYPE_KIND,
        tag,
    )
    .expect_err("a load at byte alignment may not state what it holds");
}

/// The byte-buffer door takes the claim the general one refuses only when it
/// names a one-byte element: a word store tagged as the bytes it spans lands,
/// the same store tagged as a four-byte element is the reinterpretation and is
/// refused.
#[test]
fn test_byte_type_on_word_admits_a_byte_element_and_refuses_a_wider_one() {
    let ctx = Context::new();
    let module = ctx.open_module("tbaa_word_door");
    let builder = ctx.open_builder();
    let i32_ty = ctx.types().int(IntBits::B32);
    let f = module.declare_function("w", FnParams::new().fn_type(i32_ty), None);
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));

    let slot = ir.alloca_in_entry(i32_ty, "s").expect("alloca builds");
    let word = ir
        .store_unaligned(slot, i32_ty.const_bits(7, SignFill::Zeroed))
        .expect("unaligned store builds");
    ir.ret(Some(i32_ty.const_zero().into()))
        .expect("ret builds");

    let md = MdBuilder::new(&ctx);
    let tag = md.node(&[md.string("axle.probe.byte")]);
    md.stamp_byte_type_on_word(word, PROBE_TYPE_KIND, tag, 1)
        .expect("a word in a byte buffer may state that its bytes are bytes");
    md.stamp_byte_type_on_word(word, PROBE_TYPE_KIND, tag, 4)
        .expect_err("a four-byte element claimed of a word's bytes is a reinterpretation");
}

/// The refusal is about the contradiction, not about the kind: the other
/// stamps an unaligned access legitimately carries still land on it. A door
/// that turned away every stamp would pass the test above and cost the raw
/// accesses their `!noundef` and their `!range`.
#[test]
fn test_stamp_admits_a_non_alias_kind_on_an_access_that_states_byte_alignment() {
    let ctx = Context::new();
    let module = ctx.open_module("tbaa_door_other_kind");
    let builder = ctx.open_builder();
    let i32_ty = ctx.types().int(IntBits::B32);
    let f = module.declare_function("r", FnParams::new().fn_type(i32_ty), None);
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));

    let slot = ir.alloca_in_entry(i32_ty, "s").expect("alloca builds");
    ir.store(slot, i32_ty.const_zero()).expect("store builds");
    let loaded = ir
        .load_unaligned(i32_ty, slot, "loose")
        .expect("unaligned load builds");
    let inst = loaded
        .instruction()
        .expect("an unaligned load is an instruction");
    ir.ret(Some(loaded.into())).expect("ret builds");

    MdBuilder::new(&ctx)
        .stamp(inst, "axle.probe.defined", &[])
        .expect("a reinterpreting access still holds a defined value");
}
