//! Guard_index and guard_condition.

use crate::tests::builder::bounds_and_memory::*;

#[test]
fn test_guard_index_abort_block_calls_the_abort_then_never_returns() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let abort = two_word_abort(&ctx, &module);
    let word = ctx.types().int(IntBits::B64);
    let index = i64_param(f);
    let length = word.const_bits(LENGTH, SignFill::Zeroed);
    let args = CallArgs::new().and(index).and(length);

    fb.guard_index(
        index,
        length,
        GUARD_LABELS,
        GuardAbort {
            panic_fn: abort,
            args: &args,
        },
    )
    .expect("a runtime compare emits a guard");

    let cold = block_named(f, GUARD_LABELS.split.abort_block);
    let body = block_instructions(cold);
    assert_eq!(
        body.len(),
        2,
        "the abort block is one call and a terminator"
    );
    assert!(
        body[0]
            .text()
            .contains(&format!("call void @abort(i64 %0, i64 {LENGTH})")),
        "the abort receives the index and the length, in that order: {}",
        body[0].text()
    );
    assert_eq!(opcode_of(body[1]), "unreachable");
    assert_eq!(cold.terminator(), Some(body[1]));
}

#[test]
fn test_guard_index_compares_index_against_length_and_continues_in_the_ok_block() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let abort = two_word_abort(&ctx, &module);
    let word = ctx.types().int(IntBits::B64);
    let index = i64_param(f);
    let length = word.const_bits(LENGTH, SignFill::Zeroed);
    let args = CallArgs::new().and(index).and(length);
    let entry = fb.entry_block(f).expect("the fixture has an entry");

    let emitted = fb
        .guard_index(
            index,
            length,
            GUARD_LABELS,
            GuardAbort {
                panic_fn: abort,
                args: &args,
            },
        )
        .expect("a runtime compare emits a guard");

    assert_eq!(
        entry.terminator(),
        emitted.branch,
        "the returned branch is the one that ends the guarded block"
    );
    let continued_in = fb.insert_block().map(Block::name);
    assert_eq!(
        continued_in.as_deref(),
        Some(GUARD_LABELS.split.ok_block),
        "the builder is left where execution continues"
    );
    fb.ret(Some(index.into())).expect("the ok path returns");
    let ir = module.ir_text();
    assert!(
        ir.contains(&format!("%oob.cmp = icmp uge i64 %0, {LENGTH}")),
        "the index is the left operand and the length the right:\n{ir}"
    );
    assert_valid!(module);
}

#[test]
fn test_guard_index_keeps_a_constant_true_compare_in_the_ir() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let abort = two_word_abort(&ctx, &module);
    let word = ctx.types().int(IntBits::B64);
    let index = word.const_bits(PAST_END_INDEX, SignFill::Zeroed);
    let length = word.const_bits(LENGTH, SignFill::Zeroed);
    let args = CallArgs::new().and(index).and(length);

    let emitted = fb
        .guard_index(
            index,
            length,
            GUARD_LABELS,
            GuardAbort {
                panic_fn: abort,
                args: &args,
            },
        )
        .expect("an always-tripping guard is still emitted");

    assert!(
        emitted.branch.is_some(),
        "only a constant false folds; a constant true is a caller bug worth seeing"
    );
    assert_eq!(f.block_count(), 3, "entry, abort and ok");
    assert!(module.ir_text().contains("br i1 true"));
}

#[test]
fn test_guard_index_refuses_operands_of_different_widths_and_emits_nothing() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let abort = two_word_abort(&ctx, &module);
    let narrow = ctx
        .types()
        .int(IntBits::B32)
        .const_bits(1, SignFill::Zeroed);
    let length = ctx
        .types()
        .int(IntBits::B64)
        .const_bits(LENGTH, SignFill::Zeroed);
    let before = module.ir_text();

    let refused = fb.guard_index(
        narrow,
        length,
        GUARD_LABELS,
        GuardAbort {
            panic_fn: abort,
            args: &CallArgs::new(),
        },
    );

    assert!(
        refused.is_err(),
        "an i32 index against an i64 length is no compare"
    );
    assert_eq!(module.ir_text(), before, "a refusal changes nothing");
    assert_eq!(f.block_count(), 1);
}

#[test]
fn test_guard_condition_stamps_the_proof_with_the_index_it_was_given() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let abort = two_word_abort(&ctx, &module);
    let about = ctx
        .types()
        .int(IntBits::B32)
        .const_bits(STORED_WORD, SignFill::Zeroed);
    let bad = negative(&fb, f, "bad");
    let args = CallArgs::new().and(i64_param(f)).and(i64_param(f));

    let emitted = fb
        .guard_condition(
            about,
            bad,
            GUARD_LABELS,
            GuardAbort {
                panic_fn: abort,
                args: &args,
            },
        )
        .expect("a runtime condition emits a guard");

    assert_eq!(
        emitted.proof.index(),
        about,
        "the evidence is about the value named, not the one the condition tests"
    );
    assert_eq!(emitted.proof.origin(), ProofOrigin::Guarded);
}

#[test]
fn test_guard_condition_folds_a_constant_false_and_still_names_the_index() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let abort = two_word_abort(&ctx, &module);
    let about = ctx
        .types()
        .int(IntBits::B32)
        .const_bits(STORED_WORD, SignFill::Zeroed);
    let never = Cond::assume(ctx.types().bool().const_zero());
    let args = CallArgs::new();

    let folded = fb
        .guard_condition(
            about,
            never,
            GUARD_LABELS,
            GuardAbort {
                panic_fn: abort,
                args: &args,
            },
        )
        .expect("a folded guard is still a proof");
    let emitted = fb
        .guard_condition(
            about,
            negative(&fb, f, "bad"),
            GUARD_LABELS,
            GuardAbort {
                panic_fn: abort,
                args: &CallArgs::new().and(i64_param(f)).and(i64_param(f)),
            },
        )
        .expect("a runtime condition emits a guard");

    assert!(folded.branch.is_none());
    assert_eq!(folded.proof.index(), about);
    assert_ne!(
        folded.proof.reason(),
        emitted.proof.reason(),
        "the two ways to be proven say which one it was"
    );
}

#[test]
fn test_guard_condition_names_the_abort_call_with_the_label_given() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let word = ctx.types().int(IntBits::B64);
    let signature = FnParams::new().fn_type(word);
    let abort = module.declare_function("abort_with_code", signature, None);
    let about = i64_param(f);
    let bad = negative(&fb, f, "bad");

    fb.guard_condition(
        about,
        bad,
        GUARD_LABELS,
        GuardAbort {
            panic_fn: abort,
            args: &CallArgs::new(),
        },
    )
    .expect("a runtime condition emits a guard");

    let ir = module.ir_text();
    assert!(
        ir.contains("%oob.call = call i64 @abort_with_code()"),
        "the call takes the abort_call label:\n{ir}"
    );
}

#[test]
fn test_guard_condition_refused_abort_call_adds_no_blocks() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let abort = two_word_abort(&ctx, &module);
    let bad = negative(&fb, f, "bad");
    let missing_arguments = CallArgs::new();

    let refused = fb.guard_condition(
        i64_param(f),
        bad,
        GUARD_LABELS,
        GuardAbort {
            panic_fn: abort,
            args: &missing_arguments,
        },
    );

    assert!(
        refused.is_err(),
        "an abort call with too few arguments is refused"
    );
    assert_eq!(
        f.block_count(),
        1,
        "a refusal changes nothing: the function keeps the one block it had"
    );
}
