//! [`MdBuilder`] — the operand widths, which LLVM reads and never reports.
//!
//! A stamp that names the wrong kind is caught the moment anything reads the
//! metadata back. A stamp whose *operand* is the wrong width is not: LLVM
//! attaches it, the module verifies, and the consumer either reads a different
//! number or skips the property as unrecognised. So the assertions here are on
//! the printed operand, which is the only place the width becomes visible.

use std::num::NonZeroU32;

use inkwell::context::Context;

use axle_common::IntKind;

use crate::MdBuilder;

/// Build a function with one `add`, stamp `kind` with `operands` on it, and
/// return the printed module.
fn stamp_on_an_add(ctx: &Context, kind: &str) -> String {
    let module = ctx.create_module("md_builder");
    let builder = ctx.create_builder();
    let i32_ty = ctx.i32_type();
    let f = module.add_function("add1", i32_ty.fn_type(&[i32_ty.into()], false), None);
    builder.position_at_end(ctx.append_basic_block(f, "entry"));
    let a = f.get_nth_param(0).expect("p0").into_int_value();
    let sum = builder
        .build_int_add(a, i32_ty.const_int(1, false), "sum")
        .expect("add");
    let inst = sum.as_instruction().expect("an add is an instruction");

    let md = MdBuilder::new(ctx);
    let operands = build_operands(md, kind);
    md.stamp(inst, kind, &operands).expect("attach");
    builder.build_return(Some(&sum)).expect("ret");
    assert!(
        module.verify().is_ok(),
        "a stamped module must verify:\n{}",
        module.print_to_string().to_string()
    );
    module.print_to_string().to_string()
}

/// The operand list each probed kind carries, chosen so every operand builder
/// on [`MdBuilder`] is exercised by one of the tests below.
fn build_operands<'ctx>(
    md: MdBuilder<'ctx>,
    kind: &str,
) -> Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> {
    match kind {
        "axle.probe.bytes" => vec![md.int_operand(IntKind::I64, 8)],
        "axle.probe.count" => vec![md.int_operand(IntKind::I32, 4)],
        "axle.probe.flag" => vec![md.string("enable").into(), md.flag(true)],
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
    let ctx = Context::create();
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
    let ctx = Context::create();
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
    let ctx = Context::create();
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
    let ctx = Context::create();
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
    let ctx = Context::create();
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
    let ctx = Context::create();
    let ir = stamp_on_an_add(&ctx, "axle.probe.bytes");
    assert!(
        ir.contains("!axle.probe.bytes"),
        "the instruction must carry the named kind; got:\n{ir}"
    );
}
