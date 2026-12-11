//! Edge cases of the attribute plan, the metadata builder and the proven
//! alignment, asserted on the plan's refusal or on the printed node.
//!
//! The attribute plan is applied to a declaration and checked for what LLVM
//! would reject. A refusal must leave the declaration untouched. The metadata
//! base is what LLVM reads containment from, so it must be the first operand
//! and only when that operand is a node.

use axle_common::IntBits;

use crate::annotate::{
    apply_fn_plan, AllocSizePlan, FnAttrPlan, MdBuilder, ProvenAlignment, MAX_CLAIMABLE_ALIGN,
};
use crate::calls::FnParams;
use crate::ir::Context;

/// An `allocsize` operand names an argument whose integer value is the
/// allocation size, so a pointer there is malformed. The allocator door refuses
/// this for its own parameter 0. The generic plan door must refuse it too, and
/// leave the declaration without an `allocsize`.
#[test]
fn test_apply_fn_plan_refuses_an_allocsize_argument_that_is_a_pointer() {
    let ctx = Context::new();
    let module = ctx.open_module("allocsize_on_a_pointer");
    let i64t = ctx.types().int(IntBits::B64);
    let ptr = ctx.types().pointer();
    let f = module.declare_function(
        "alloc_like",
        FnParams::new().and(ptr).and(i64t).fn_type(ptr),
        None,
    );
    let plan = FnAttrPlan {
        allocsize: Some(AllocSizePlan::bytes(0)),
        ..Default::default()
    };

    assert!(
        apply_fn_plan(ctx.types(), f, &plan).is_err(),
        "argument 0 is a pointer, not the integer size allocsize reads"
    );
    assert!(
        !module.ir_text().contains("allocsize("),
        "a refused plan must attach nothing"
    );
}

/// The same plan naming the integer argument is well formed and lands on the
/// declaration as `allocsize(1)`.
#[test]
fn test_apply_fn_plan_accepts_an_allocsize_argument_that_is_an_integer() {
    let ctx = Context::new();
    let module = ctx.open_module("allocsize_on_an_integer");
    let i64t = ctx.types().int(IntBits::B64);
    let ptr = ctx.types().pointer();
    let f = module.declare_function(
        "alloc_like",
        FnParams::new().and(ptr).and(i64t).fn_type(ptr),
        None,
    );
    let plan = FnAttrPlan {
        allocsize: Some(AllocSizePlan::bytes(1)),
        ..Default::default()
    };

    assert!(
        apply_fn_plan(ctx.types(), f, &plan).is_ok(),
        "argument 1 is an i64 and a well-formed allocsize operand"
    );
    assert!(
        module.ir_text().contains("allocsize(1)"),
        "the operand must reach the declaration"
    );
}

/// The base of a node whose first operand is a node is that node: LLVM's
/// struct-path analysis reads containment from it.
#[test]
fn test_base_node_answers_the_first_operand_when_it_is_a_node() {
    let ctx = Context::new();
    let md = MdBuilder::new(&ctx);
    let inner = md.node(&[md.string("inner")]);
    let outer = md.node(&[inner.as_operand(), md.string("tail")]);

    assert_eq!(
        outer.base_node(),
        Some(inner),
        "the first operand is the base"
    );
}

/// A node whose first operand is a string has no base, even when a later
/// operand is a node. Reading the last operand would name a containment that
/// the tag does not state.
#[test]
fn test_base_node_is_none_when_the_first_operand_is_a_string() {
    let ctx = Context::new();
    let md = MdBuilder::new(&ctx);
    let inner = md.node(&[md.string("inner")]);
    let outer = md.node(&[md.string("not a base"), inner.as_operand()]);

    assert_eq!(
        outer.base_node(),
        None,
        "a string first operand states no containment"
    );
}

/// An empty node has no first operand, so it has no base.
#[test]
fn test_base_node_is_none_for_an_empty_node() {
    let ctx = Context::new();
    let md = MdBuilder::new(&ctx);

    assert_eq!(md.node(&[]).base_node(), None);
}

/// Every empty string operand is rewritten along with the non-empty ones. An
/// empty string is still a string operand, so a rewrite that skips it leaves a
/// stale producer name behind.
#[test]
fn test_overwrite_named_metadata_strings_rewrites_empty_string_operands() {
    let ctx = Context::new();
    let module = ctx
        .parse_ir(
            "!axle.probe = !{!0}\n!0 = !{!\"\", !\"Axle\", !\"\"}\n".as_bytes(),
            "empty_probe",
        )
        .expect("the fixture must parse");

    module.overwrite_named_metadata_strings("axle.probe", "Axle");

    let ir = module.ir_text();
    assert!(
        ir.contains(r#"!{!"Axle", !"Axle", !"Axle"}"#),
        "every operand, empty or not, is rewritten:\n{ir}"
    );
    assert!(
        !ir.contains("!\"\""),
        "an empty string operand survived:\n{ir}"
    );
}

/// A proof of a power of two wider than the exponent field is clamped to the
/// cap, and an exponent that already fits is not clamped below its value. An
/// unclamped shift by the full exponent would overflow the word.
#[test]
fn test_proven_alignment_from_exponent_clamps_an_exponent_past_the_word() {
    const FITS_THE_CAP: u32 = 4;

    assert_eq!(
        ProvenAlignment::from_exponent(u32::MAX).bytes(),
        MAX_CLAIMABLE_ALIGN,
        "an exponent past the word is capped, not shifted"
    );
    assert_eq!(
        ProvenAlignment::from_exponent(FITS_THE_CAP).bytes(),
        1 << FITS_THE_CAP,
        "an exponent under the cap is stated as is"
    );
}
