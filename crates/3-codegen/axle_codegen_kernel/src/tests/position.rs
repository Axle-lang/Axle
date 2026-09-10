//! The insertion-point contract: an excursion elsewhere in the function
//! must not move the caller.
//!
//! These tests assert **instruction order inside a block**, not validity.
//! That is deliberate: a lost insertion point sometimes produces a
//! use-before-def `module.verify()` rejects, and sometimes produces a
//! perfectly valid function whose instructions run in the wrong order. Only
//! the second half is a silent miscompile, so only an order assertion
//! catches both.

use inkwell::context::Context;

use super::i64_fn_fixture;
use crate::ir::IrError;
use crate::ir::{Block, FnBuilder};

/// The names of `bb`'s instructions, in order. Unnamed instructions (a
/// terminator, a store) contribute their opcode instead, so the sequence
/// reads as the block does.
fn instruction_order(bb: Block<'_>) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = bb.first_instruction();
    while let Some(inst) = cur {
        let name = inst
            .get_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("<{:?}>", inst.get_opcode()));
        out.push(name);
        cur = inst.get_next_instruction();
    }
    out
}

/// The regression this whole module exists for.
///
/// A caller parked *before* an instruction — a legitimate position, and the
/// only kind `position_before` produces — calls `alloca_in_entry` and then
/// keeps emitting. Its emissions must still land at the point it chose.
///
/// A helper that "restores" by re-positioning at the end of the saved
/// **block** cannot do that: `get_insert_block` yields the block and drops
/// the position within it, so the caller silently resumes at the end of the
/// block and everything after the excursion is emitted in the wrong order.
/// The IR here stays valid either way — nothing but this assertion
/// distinguishes the two.
#[test]
fn test_alloca_in_entry_from_a_mid_block_position_keeps_the_emission_order() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);
    let p = f
        .get_nth_param(0)
        .expect("the fixture declares one parameter")
        .into_int_value();

    let a = fb.int_add(p, p, "a").expect("add");
    let last = fb.int_add(a, a, "last").expect("add");

    // Park mid-block: the builder now inserts *before* `last`.
    let last_inst = last.as_instruction().expect("an add is an instruction");
    fb.position_before(&last_inst);

    let slot = fb.alloca_in_entry(i64t, "slot").expect("entry alloca");
    // Emitted after the excursion — this is what must not move.
    let mid = fb.int_add(a, a, "mid").expect("add");

    let entry = fb
        .insert_block()
        .expect("the fixture sits in the entry block");
    assert_eq!(
        instruction_order(entry),
        vec!["slot", "a", "mid", "last"],
        "an emission after `alloca_in_entry` must land at the caller's own \
         insertion point, not at the end of its block"
    );

    fb.position(entry);
    fb.store(slot, mid).expect("store");
    fb.ret(Some(&last)).expect("ret");
    assert_valid!(module);
}

/// The scope form of the same contract, stated directly: running an
/// excursion before some instruction leaves the caller exactly where it was.
#[test]
fn test_with_position_before_leaves_the_callers_insertion_point_untouched() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);
    let p = f
        .get_nth_param(0)
        .expect("the fixture declares one parameter")
        .into_int_value();

    let a = fb.int_add(p, p, "a").expect("add");
    let last = fb.int_add(a, a, "last").expect("add");
    let last_inst = last.as_instruction().expect("an add is an instruction");
    fb.position_before(&last_inst);

    let a_inst = a.as_instruction().expect("an add is an instruction");
    fb.with_position_before(&a_inst, |scoped| scoped.alloca(i64t, "hoisted"))
        .expect("the scope runs");

    let mid = fb.int_add(a, a, "mid").expect("add");

    let entry = fb
        .insert_block()
        .expect("the fixture sits in the entry block");
    assert_eq!(
        instruction_order(entry),
        vec!["hoisted", "a", "mid", "last"],
        "the scope must place its own emission, and only its own emission"
    );

    fb.position(entry);
    fb.ret(Some(&mid)).expect("ret");
    assert_valid!(module);
}

/// "After an instruction" is the position an `alloca`'s `lifetime.start` and
/// its null-init store need: before it, the alloca does not dominate its own
/// use. When a successor exists, that means inserting before the successor.
#[test]
fn test_with_position_after_inserts_between_the_instruction_and_its_successor() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let p = f
        .get_nth_param(0)
        .expect("the fixture declares one parameter")
        .into_int_value();

    let a = fb.int_add(p, p, "a").expect("add");
    let b = fb.int_add(a, a, "b").expect("add");
    let a_inst = a.as_instruction().expect("an add is an instruction");

    fb.with_position_after(&a_inst, |scoped| scoped.int_add(a, a, "after.a"))
        .expect("the scope runs");

    let entry = fb
        .insert_block()
        .expect("the fixture sits in the entry block");
    assert_eq!(
        instruction_order(entry),
        vec!["a", "after.a", "b"],
        "the emission must sit between the instruction and its successor"
    );

    fb.ret(Some(&b)).expect("ret");
    assert_valid!(module);
}

/// The other spelling of "after": the instruction is currently last, so the
/// only position after it is the end of its block.
#[test]
fn test_with_position_after_on_a_last_instruction_appends_to_the_block() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let p = f
        .get_nth_param(0)
        .expect("the fixture declares one parameter")
        .into_int_value();

    let a = fb.int_add(p, p, "a").expect("add");
    let a_inst = a.as_instruction().expect("an add is an instruction");

    let appended = fb
        .with_position_after(&a_inst, |scoped| scoped.int_add(a, a, "tail"))
        .expect("the scope runs");

    let entry = fb
        .insert_block()
        .expect("the fixture sits in the entry block");
    assert_eq!(
        instruction_order(entry),
        vec!["a", "tail"],
        "with no successor, `after` is the end of the block"
    );

    fb.ret(Some(&appended)).expect("ret");
    assert_valid!(module);
}

/// An instruction detached from any block has no "after"; the scope refuses
/// it as a typed error rather than positioning nowhere and emitting into the
/// void.
#[test]
fn test_with_position_after_an_orphan_instruction_is_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let p = f
        .get_nth_param(0)
        .expect("the fixture declares one parameter")
        .into_int_value();

    let a = fb.int_add(p, p, "a").expect("add");
    let a_inst = a.as_instruction().expect("an add is an instruction");
    a_inst.remove_from_basic_block();

    assert!(
        matches!(
            fb.with_position_after(&a_inst, |scoped| scoped.int_add(a, a, "never")),
            Err(IrError::Shape { .. })
        ),
        "an instruction outside a block has no insertion point after it"
    );
}
