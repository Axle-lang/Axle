//! MdBuilder.

use crate::tests::annotate::annotation_doors::*;

/// An empty operand list is the presence marker `!nonnull` and `!noundef` attach
/// as; a stamp that padded it with a placeholder would change what they claim.
#[test]
fn test_stamp_with_no_operands_prints_the_presence_marker() {
    let ir = stamped_text(|_| Vec::new());

    assert!(ir.contains("!{}"), "an empty node is `!{{}}`:\n{ir}");
}

/// Two nodes of the same operands are one node: a consumer comparing identities
/// would otherwise see two claims where the back end made one.
#[test]
fn test_node_of_equal_operands_is_one_node() {
    let ctx = Context::new();
    let md = MdBuilder::new(&ctx);

    assert_eq!(
        md.node(&[md.string("leaf"), md.int_operand(IntKind::I64, SAMPLE)]),
        md.node(&[md.string("leaf"), md.int_operand(IntKind::I64, SAMPLE)]),
    );
}

/// A TBAA tag reads its operands by position, so the order is part of what the
/// node says.
#[test]
fn test_node_operand_order_is_part_of_its_identity() {
    let ctx = Context::new();
    let md = MdBuilder::new(&ctx);
    let first = md.string("first");
    let second = md.string("second");

    assert_ne!(md.node(&[first, second]), md.node(&[second, first]));
}

/// Every signed kind prints at its own width and no other: the instruction under
/// the stamp is an `i32`, so a width borrowed from it is wrong for three of four.
#[test]
fn test_int_operand_signed_kinds_print_at_their_own_width() {
    let cases = [
        (IntKind::I8, "!{i8 5}"),
        (IntKind::I16, "!{i16 5}"),
        (IntKind::I32, "!{i32 5}"),
        (IntKind::I64, "!{i64 5}"),
    ];
    for (kind, expected) in cases {
        let ir = stamped_text(|md| vec![md.int_operand(kind, SAMPLE)]);

        assert!(
            ir.contains(expected),
            "{kind:?} must print `{expected}`:\n{ir}"
        );
    }
}

/// Signedness does not reach the operand: an unsigned kind is the same-width
/// integer, and a wider type for it would state a different interval.
#[test]
fn test_int_operand_unsigned_kinds_print_at_the_same_width_as_signed() {
    let cases = [(IntKind::U8, "!{i8 5}"), (IntKind::U16, "!{i16 5}")];
    for (kind, expected) in cases {
        let ir = stamped_text(|md| vec![md.int_operand(kind, SAMPLE)]);

        assert!(
            ir.contains(expected),
            "{kind:?} must print `{expected}`:\n{ir}"
        );
    }
}

/// The false flag is `i1 false`, not an absent property and not a wider zero.
#[test]
fn test_flag_false_prints_as_i1_false() {
    let ir = stamped_text(|md| vec![md.flag(false)]);

    assert!(
        ir.contains("!{i1 false}"),
        "a false hint is `i1 false`:\n{ir}"
    );
    assert!(!ir.contains("i1 true"), "no true flag was stamped:\n{ir}");
}

/// The explicit-width door answers at every width asked, including the narrowest
/// and one no machine integer has.
#[test]
fn test_int_operand_of_width_prints_at_each_width_asked_for() {
    struct Case {
        bits: u32,
        value: u64,
        printed: &'static str,
    }
    let cases = [
        Case {
            bits: 1,
            value: 1,
            printed: "!{i1 true}",
        },
        Case {
            bits: 7,
            value: SAMPLE,
            printed: "!{i7 5}",
        },
        Case {
            bits: 16,
            value: 300,
            printed: "!{i16 300}",
        },
        Case {
            bits: 128,
            value: SAMPLE,
            printed: "!{i128 5}",
        },
    ];
    for case in cases {
        let ir = stamped_text(|md| {
            vec![md
                .int_operand_of_width(width(case.bits), case.value)
                .expect("LLVM holds this width")]
        });

        assert!(
            ir.contains(case.printed),
            "width {} must print `{}`:\n{ir}",
            case.bits,
            case.printed
        );
    }
}

/// `taken` weights the true edge. Swapped, the cold block is laid out on the hot
/// path and nothing reports it.
#[test]
fn test_branch_weights_keep_the_taken_weight_first() {
    for (taken, not_taken) in [(HOT_WEIGHT, COLD_WEIGHT), (COLD_WEIGHT, HOT_WEIGHT)] {
        let ctx = Context::new();
        let (module, branch) = module_with_a_branch(&ctx);
        let md = MdBuilder::new(&ctx);
        md.stamp_node(branch, "prof", md.branch_weights(taken, not_taken))
            .expect("a branch takes !prof");

        let ir = module.ir_text();
        let expected = format!("!\"branch_weights\", i32 {taken}, i32 {not_taken}");
        assert!(ir.contains(&expected), "expected `{expected}`:\n{ir}");
    }
}

/// A node built once and attached twice stays one node, which is what a consumer
/// keying on identity needs.
#[test]
fn test_stamp_node_shares_one_node_between_two_instructions() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_shared");
    let builder = ctx.open_builder();
    let i32_ty = ctx.types().int(IntBits::B32);
    let f = module.declare_function("two", FnParams::new().and(i32_ty).fn_type(i32_ty), None);
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    let a = f
        .param(0)
        .and_then(Value::as_int)
        .expect("the fixture takes one i32");
    let first = ir.int_add(a, a, "first").expect("first add");
    let second = ir.int_add(first, a, "second").expect("second add");
    ir.ret(Some(second.into())).expect("ret");

    let md = MdBuilder::new(&ctx);
    let node = md.node(&[md.string("shared")]);
    for sum in [first, second] {
        md.stamp_node(
            sum.instruction().expect("an add"),
            "axle.probe.shared",
            node,
        )
        .expect("attach");
    }

    let text = module.ir_text();
    assert_eq!(text.matches("!axle.probe.shared").count(), 2, "{text}");
    assert_eq!(text.matches("!{!\"shared\"}").count(), 1, "{text}");
}

/// A node nested in another keeps its place in the operand list.
#[test]
fn test_node_nests_another_node_as_a_leading_operand() {
    let ctx = Context::new();
    let (module, inst) = module_with_an_add(&ctx);
    let md = MdBuilder::new(&ctx);
    let inner = md.node(&[md.string("leaf")]);
    let outer = md.node(&[inner.as_operand(), md.int_operand(IntKind::I64, 0)]);
    md.stamp_node(inst, PROBE_KIND, outer).expect("attach");

    let ir = module.ir_text();
    assert!(
        ir.contains("!{!\"leaf\"}"),
        "the inner node is defined:\n{ir}"
    );
    assert!(
        ir.contains(", i64 0}"),
        "the integer follows the node:\n{ir}"
    );
}

/// A byte-wide unaligned access does not reinterpret anything: its natural
/// alignment already is one, so the claim stays admissible there.
#[test]
fn test_stamp_bytes_type_admits_an_unaligned_byte_wide_access() {
    let ctx = Context::new();
    let fixture = access_fixture(&ctx);
    let md = MdBuilder::new(&ctx);
    let tag = md.node(&[md.string("axle.probe.byte")]);

    md.stamp_bytes_type(fixture.unaligned_byte_store, TYPE_KIND, tag)
        .expect("a byte store states nothing a type claim contradicts");

    assert!(fixture.module.ir_text().contains(TYPE_KIND));
}

/// The refusal names its door, and it changes nothing: a half-applied stamp
/// would be the contradiction it exists to stop.
#[test]
fn test_stamp_bytes_type_refusal_names_the_door_and_stamps_nothing() {
    let ctx = Context::new();
    let fixture = access_fixture(&ctx);
    let md = MdBuilder::new(&ctx);
    let tag = md.node(&[md.string("axle.probe.leaf")]);

    for access in [fixture.unaligned_store, fixture.unaligned_load] {
        let refused = refusal(md.stamp_bytes_type(access, TYPE_KIND, tag));

        assert!(shape_names(&refused, "stamp_bytes_type"), "{refused:?}");
    }
    assert!(!fixture.module.ir_text().contains(TYPE_KIND));
}

/// Only an access can contradict a type claim; any other instruction takes it.
#[test]
fn test_stamp_bytes_type_admits_an_instruction_that_is_no_access() {
    let ctx = Context::new();
    let (module, inst) = module_with_an_add(&ctx);
    let md = MdBuilder::new(&ctx);
    let tag = md.node(&[md.string("axle.probe.leaf")]);

    md.stamp_bytes_type(inst, TYPE_KIND, tag)
        .expect("an add holds no bytes to reinterpret");

    assert!(module.ir_text().contains(TYPE_KIND));
}

/// The byte-buffer door refuses every element size but one, whatever the access.
#[test]
fn test_stamp_byte_type_on_word_refuses_every_element_but_one_byte() {
    let ctx = Context::new();
    let fixture = access_fixture(&ctx);
    let md = MdBuilder::new(&ctx);
    let tag = md.node(&[md.string("axle.probe.byte")]);

    for element_bytes in NON_BYTE_ELEMENTS {
        let refused = refusal(md.stamp_byte_type_on_word(
            fixture.unaligned_store,
            TYPE_KIND,
            tag,
            element_bytes,
        ));

        assert!(
            shape_names(&refused, "stamp_byte_type_on_word"),
            "{element_bytes}: {refused:?}"
        );
    }
    assert!(!fixture.module.ir_text().contains(TYPE_KIND));
}

/// The refusal is about the element, not the access: a naturally aligned store
/// claimed at a wide element is refused as well.
#[test]
fn test_stamp_byte_type_on_word_refuses_a_wide_element_on_an_aligned_store() {
    let ctx = Context::new();
    let fixture = access_fixture(&ctx);
    let md = MdBuilder::new(&ctx);
    let tag = md.node(&[md.string("axle.probe.byte")]);

    refusal(md.stamp_byte_type_on_word(fixture.natural_store, TYPE_KIND, tag, 4));
}

/// A one-byte element lands on the store and on the load alike.
#[test]
fn test_stamp_byte_type_on_word_admits_a_byte_element_on_store_and_load() {
    let ctx = Context::new();
    let fixture = access_fixture(&ctx);
    let md = MdBuilder::new(&ctx);
    let tag = md.node(&[md.string("axle.probe.byte")]);

    for access in [fixture.unaligned_store, fixture.unaligned_load] {
        md.stamp_byte_type_on_word(access, TYPE_KIND, tag, 1)
            .expect("a word access may state that its bytes are bytes");
    }

    let ir = fixture.module.ir_text();
    assert_eq!(ir.matches("!axle.probe.bytes_type").count(), 2, "{ir}");
}
