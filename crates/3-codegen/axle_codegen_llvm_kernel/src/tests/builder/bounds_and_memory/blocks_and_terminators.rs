//! Blocks and terminators.

use crate::tests::builder::bounds_and_memory::*;

#[test]
fn test_append_without_a_positioned_block_is_a_shape_refusal() {
    let ctx = Context::new();
    let builder = ctx.open_builder();
    let fb = builder.ir();

    let (invariant, _detail) = shape(
        fb.append("orphan")
            .expect_err("no function is positioned to append to"),
    );

    assert_eq!(invariant, NO_FUNCTION_POSITIONED);
}

#[test]
fn test_append_adds_blocks_after_the_existing_ones_in_creation_order() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    fb.append("first")
        .expect("the fixture positions a function");
    fb.append("second")
        .expect("the fixture positions a function");

    let names: Vec<String> = f.blocks().map(Block::name).collect();
    assert_eq!(names, ["entry", "first", "second"]);
}

#[test]
fn test_entry_block_of_a_declaration_is_a_shape_refusal() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let declaration = module.declare_function(
        "declared_only",
        FnParams::new().fn_type_void(ctx.types()),
        None,
    );

    let (invariant, _detail) = shape(
        fb.entry_block(declaration)
            .expect_err("a declaration has no body to have an entry"),
    );

    assert_eq!(invariant, NO_ENTRY_BLOCK);
}

#[test]
fn test_block_of_names_the_block_and_is_none_once_the_instruction_is_detached() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let param = i64_param(f);
    let entry = fb.entry_block(f).expect("the fixture has an entry");
    let twice = fb
        .int_add(param, param, "twice")
        .expect("add builds")
        .instruction()
        .expect("an add is an instruction");

    assert_eq!(fb.block_of(twice), Some(entry));
    twice.detach_from_block();
    assert_eq!(
        fb.block_of(twice),
        None,
        "a detached instruction is in no block"
    );
}

#[test]
fn test_br_is_the_terminator_of_its_block_and_names_the_target() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let entry = fb.entry_block(f).expect("the fixture has an entry");
    let next = fb.append("next").expect("the fixture positions a function");

    let branch = fb.br(next).expect("br builds");

    assert_eq!(entry.terminator(), Some(branch));
    assert!(
        branch.text().contains("br label %next"),
        "{}",
        branch.text()
    );
}

#[test]
fn test_cond_br_takes_the_true_edge_first_and_the_false_edge_second() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let yes = fb.append("yes").expect("the fixture positions a function");
    let no = fb.append("no").expect("the fixture positions a function");
    let cond = negative(&fb, f, "c");

    let branch = fb.cond_br(cond, yes, no).expect("cond_br builds");

    assert!(
        branch.text().contains("br i1 %c, label %yes, label %no"),
        "{}",
        branch.text()
    );
}

#[test]
fn test_phi_mismatch_reports_the_first_offending_edge_by_index() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let entry = fb.insert_block().expect("the fixture positions the entry");
    let other = fb
        .append("other")
        .expect("the fixture positions a function");

    let (invariant, detail) = shape(
        fb.phi(
            i64t,
            &[
                (i64t.const_zero().into(), entry),
                (ctx.types().float(FloatBits::B64).const_zero().into(), other),
                (fb.const_null().into(), entry),
            ],
            "p",
        )
        .expect_err("edges 1 and 2 are not i64"),
    );

    assert_eq!(invariant, PHI_TYPE_MISMATCH);
    let detail = detail.expect("the refusal carries the offending edge");
    assert!(
        detail.starts_with("edge 1 carries"),
        "the first mismatch is the one reported: {detail}"
    );
}

#[test]
fn test_phi_duplicate_predecessor_names_the_repeated_block() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let entry = fb.insert_block().expect("the fixture positions the entry");
    let other = fb
        .append("other")
        .expect("the fixture positions a function");
    let before = module.ir_text();

    let (invariant, detail) = shape(
        fb.phi(
            i64t,
            &[
                (i64t.const_zero().into(), entry),
                (i64t.const_bits(1, SignFill::Zeroed).into(), other),
                (i64t.const_bits(2, SignFill::Zeroed).into(), other),
            ],
            "p",
        )
        .expect_err("`other` carries two different values"),
    );

    assert_eq!(invariant, PHI_DUPLICATE_PRED);
    assert_eq!(detail.as_deref(), Some("predecessor `other`"));
    assert_eq!(module.ir_text(), before, "a refused φ emits nothing");
}

#[test]
fn test_phi_keeps_its_incoming_edges_in_the_order_given() {
    const FROM_THEN: u64 = 10;
    const FROM_ELSE: u64 = 20;
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);
    let then_bb = fb.append("then").expect("the fixture positions a function");
    let else_bb = fb.append("else").expect("the fixture positions a function");
    let merge = fb
        .append("merge")
        .expect("the fixture positions a function");
    fb.position(merge);

    let joined = fb
        .phi(
            i64t,
            &[
                (i64t.const_bits(FROM_THEN, SignFill::Zeroed).into(), then_bb),
                (i64t.const_bits(FROM_ELSE, SignFill::Zeroed).into(), else_bb),
            ],
            "j",
        )
        .expect("two matching edges");

    let text = joined.instruction().expect("a φ is an instruction").text();
    assert!(
        text.contains(&format!("[ {FROM_THEN}, %then ], [ {FROM_ELSE}, %else ]")),
        "{text}"
    );
}
