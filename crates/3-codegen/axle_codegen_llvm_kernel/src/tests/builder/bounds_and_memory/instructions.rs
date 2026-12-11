//! Instructions.

use crate::tests::builder::bounds_and_memory::*;

#[test]
fn test_instruction_next_walks_a_block_in_emission_order_and_ends_at_none() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let word = ctx.types().int(IntBits::B64);
    let slot = fb.alloca_in_entry(word, "s").expect("an entry slot");
    fb.store(slot, word.const_zero()).expect("store builds");
    fb.load(word, slot, "v").expect("load builds");
    fb.ret(Some(i64_param(f).into())).expect("ret builds");
    let entry = fb.entry_block(f).expect("the fixture has an entry");

    let order: Vec<String> = block_instructions(entry)
        .into_iter()
        .map(opcode_of)
        .collect();

    assert_eq!(order, ["alloca", "store", "load", "ret"]);
    let last = entry.last_instruction().expect("the block is not empty");
    assert_eq!(last.next(), None, "the terminator has no successor");
}

#[test]
fn test_value_name_is_none_for_a_store_and_for_an_unnamed_computation() {
    let ctx = Context::new();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let param = i64_param(f);
    let word = ctx.types().int(IntBits::B64);
    let slot = fb.alloca_in_entry(word, "s").expect("an entry slot");

    let named = fb
        .int_add(param, param, "sum")
        .expect("add builds")
        .instruction()
        .expect("an add is an instruction");
    let unnamed = fb
        .int_add(param, param, "")
        .expect("add builds")
        .instruction()
        .expect("an add is an instruction");
    let store = fb.store(slot, param).expect("store builds");

    assert_eq!(named.value_name().as_deref(), Some("sum"));
    assert_eq!(unnamed.value_name(), None);
    assert_eq!(store.value_name(), None, "a store computes no value");
}

#[test]
fn test_erase_if_unused_keeps_an_instruction_a_later_one_still_reads() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let word = ctx.types().int(IntBits::B64);
    let slot = fb.alloca_in_entry(word, "s").expect("an entry slot");
    let loaded = fb.load(word, slot, "v").expect("load builds");
    let read = loaded.instruction().expect("a load is an instruction");
    let sum = fb.int_add(loaded, loaded, "sum").expect("add builds");
    let entry = fb.entry_block(f).expect("the fixture has an entry");
    let before = block_instructions(entry).len();

    assert!(!read.erase_if_unused(), "the add still reads the load");

    assert_eq!(block_instructions(entry).len(), before);
    assert_eq!(read.block(), Some(entry));
    fb.ret(Some(sum.into())).expect("ret builds");
    assert_valid!(module);
}

#[test]
fn test_erase_if_unused_removes_an_instruction_nothing_reads() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let param = i64_param(f);
    let dead = fb
        .int_add(param, param, "dead")
        .expect("add builds")
        .instruction()
        .expect("an add is an instruction");
    let entry = fb.entry_block(f).expect("the fixture has an entry");
    let before = block_instructions(entry).len();

    assert!(dead.erase_if_unused());

    assert_eq!(block_instructions(entry).len(), before - 1);
    fb.ret(Some(param.into())).expect("ret builds");
    assert_valid!(module);
}

#[test]
fn test_set_alignment_is_accepted_by_an_alloca_and_refused_by_a_call() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let byte = ctx.types().int(IntBits::B8);
    let slot = fb.alloca_in_entry(byte, "slot").expect("an entry slot");
    let callee = module.declare_function("noop", FnParams::new().fn_type_void(ctx.types()), None);
    let call = fb
        .call(callee, &CallArgs::new(), "")
        .expect("call builds")
        .instruction()
        .expect("a call is an instruction");
    let proven = ProvenAlignment::claim(STATED_ALIGN).expect("a power of two");

    let alloca = slot.instruction().expect("an alloca is an instruction");

    assert!(alloca.set_alignment(proven));
    assert!(
        alloca.text().contains(&format!("align {STATED_ALIGN}")),
        "{}",
        alloca.text()
    );
    assert!(
        !call.set_alignment(proven),
        "a call has no memory operand to align"
    );
}

#[test]
fn test_exception_pad_instructions_are_flagged_and_nothing_else() {
    let ctx = Context::new();
    let module = ctx.parse_ir(EH_IR.as_bytes(), "eh").expect("the IR parses");
    let with_pad = module.function("with_pad").expect("defined in the IR");
    let plain = module.function("plain").expect("defined in the IR");

    let mut flagged: Vec<String> = with_pad
        .blocks()
        .flat_map(block_instructions)
        .filter(|instruction| instruction.is_eh_pad())
        .map(opcode_of)
        .collect();
    flagged.sort();

    assert_eq!(flagged, ["invoke", "landingpad", "resume"]);
    assert!(with_pad.has_eh_pad());
    assert!(!plain.has_eh_pad());
}

#[test]
fn test_clear_personality_detaches_it_idempotently_and_leaves_the_pads() {
    let ctx = Context::new();
    let module = ctx.parse_ir(EH_IR.as_bytes(), "eh").expect("the IR parses");
    let with_pad = module.function("with_pad").expect("defined in the IR");
    let plain = module.function("plain").expect("defined in the IR");
    assert!(with_pad.has_personality(), "fixture precondition");
    assert!(!plain.has_personality(), "fixture precondition");

    with_pad.clear_personality();
    with_pad.clear_personality();
    plain.clear_personality();

    assert!(!with_pad.has_personality());
    assert!(!plain.has_personality());
    assert!(
        with_pad.has_eh_pad(),
        "only the personality is cleared, the body keeps its pads"
    );
}

#[test]
fn test_call_site_answers_its_instruction_for_a_void_and_a_valued_call() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let word = ctx.types().int(IntBits::B64);
    let void_callee = module.declare_function("v", FnParams::new().fn_type_void(ctx.types()), None);
    let valued_callee = module.declare_function("w", FnParams::new().fn_type(word), None);

    let void_site = fb
        .call(void_callee, &CallArgs::new(), "")
        .expect("call builds");
    let valued_site = fb
        .call(valued_callee, &CallArgs::new(), "r")
        .expect("call builds");

    let void_text = void_site
        .instruction()
        .expect("a void call is an instruction")
        .text();
    let valued_text = valued_site
        .instruction()
        .expect("a valued call is an instruction")
        .text();
    assert!(void_text.contains("call void @v()"), "{void_text}");
    assert!(valued_text.contains("%r = call i64 @w()"), "{valued_text}");
}

#[test]
fn test_mark_tail_call_marks_only_the_site_it_is_asked_of() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let word = ctx.types().int(IntBits::B64);
    let callee = module.declare_function("w", FnParams::new().fn_type(word), None);
    let marked = fb.call(callee, &CallArgs::new(), "a").expect("call builds");
    let plain = fb.call(callee, &CallArgs::new(), "b").expect("call builds");
    let marked_instruction = marked.instruction().expect("a call is an instruction");
    assert!(
        !marked_instruction.text().contains("tail call"),
        "fixture precondition"
    );

    marked.mark_tail_call();

    assert!(marked_instruction.text().contains("tail call i64 @w()"));
    let plain_text = plain
        .instruction()
        .expect("a call is an instruction")
        .text();
    assert!(!plain_text.contains("tail call"), "{plain_text}");
}
