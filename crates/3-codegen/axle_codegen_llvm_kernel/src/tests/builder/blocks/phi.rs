//! φ well-formedness — both the one-shot [`FnBuilder::phi`] and the
//! two-phase [`PhiSeal`](crate::ir::PhiSeal).
//!
//! An empty φ and a type-inconsistent φ are invalid IR that links: LLVM
//! only rejects them at `verify()`, far from the lowerer that built them.
//! Both guards are therefore returned errors rather than `debug_assert!`s,
//! which is exactly what makes them testable in every build profile.
//!
//! The load-bearing case is the loop header: the body reads the φ's SSA
//! value *before* the back-edge predecessor exists, so the value handed
//! out early and the value `seal` returns must be the same node — an
//! induction variable that silently split into two would miscompile every
//! loop.

use axle_common::IntBits;

use crate::builder::{IntCmp, PHI_DUPLICATE_PRED, PHI_EMPTY, PHI_TYPE_MISMATCH};
use crate::ir::{Context, IrError, Value};
use crate::tests::i64_fn_fixture;
use crate::types::{FloatBits, Repr};
use crate::widths::SignFill;

#[test]
fn test_phi_two_matching_incomings_joins_the_branches() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let then_bb = fb.append("then").unwrap();
    let else_bb = fb.append("else").unwrap();
    let merge = fb.append("merge").unwrap();
    let p = f.param(0).and_then(Value::as_int).unwrap();
    let cond = fb
        .int_compare(IntCmp::Ne, p, i64t.const_zero(), "c")
        .unwrap();
    fb.cond_br(cond, then_bb, else_bb).unwrap();
    for bb in [then_bb, else_bb] {
        fb.position(bb);
        fb.br(merge).unwrap();
    }

    fb.position(merge);
    let joined = fb
        .phi(
            i64t,
            &[
                (i64t.const_bits(10, SignFill::Zeroed).into(), then_bb),
                (i64t.const_bits(20, SignFill::Zeroed).into(), else_bb),
            ],
            "j",
        )
        .unwrap();

    let want: Repr = i64t.into();
    assert_eq!(joined.repr(), want, "the φ carries the type asked for");
    fb.ret(Some(joined)).unwrap();
    assert_valid!(module);
}

#[test]
fn test_phi_second_incoming_mismatch_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let entry = fb.insert_block().unwrap();

    // The first incoming matches and the second does not. A guard that only
    // inspected `incomings[0]` would wave this through into invalid IR.
    let r = fb.phi(
        i64t,
        &[
            (i64t.const_zero().into(), entry),
            (ctx.types().float(FloatBits::B64).const_zero().into(), entry),
        ],
        "p",
    );
    assert!(matches!(r, Err(IrError::Shape { invariant: m, .. }) if m == PHI_TYPE_MISMATCH));
}

#[test]
fn test_phi_same_width_different_kind_incoming_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let entry = fb.insert_block().unwrap();

    // i64 and f64 are both 64 bits wide: a guard comparing bit widths rather
    // than LLVM types would accept this, and the φ would be invalid IR.
    let r = fb.phi(
        ctx.types().int(IntBits::B64),
        &[(ctx.types().float(FloatBits::B64).const_zero().into(), entry)],
        "p",
    );
    assert!(matches!(r, Err(IrError::Shape { .. })));
}

#[test]
fn test_phi_seal_hands_back_the_same_node_the_body_read() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let entry = fb.insert_block().unwrap();

    let mut phi = fb.phi_seal(i64t, "induction").unwrap();
    // The loop-header contract: the body reads the value before the back-edge
    // predecessor exists.
    let early = phi.value();
    let want: Repr = i64t.into();
    assert_eq!(
        early.repr(),
        want,
        "the pre-seal value is already typed, so the body can use it"
    );

    phi.add_incoming(i64t.const_zero(), entry);
    let sealed = phi.seal().unwrap();
    assert_eq!(
        sealed, early,
        "seal must return the very node the body read: a rebuilt φ would split \
         the induction variable in two and miscompile the loop"
    );
}

#[test]
fn test_phi_seal_two_matching_incomings_seals_to_the_phi_type() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let entry = fb.insert_block().unwrap();
    let other = fb.append("other").unwrap();

    let mut phi = fb.phi_seal(i64t, "p").unwrap();
    phi.add_incoming(i64t.const_zero(), entry)
        .add_incoming(i64t.const_bits(1, SignFill::Zeroed), other);
    let sealed = phi.seal().unwrap();

    let want: Repr = i64t.into();
    assert_eq!(sealed.repr(), want);
}

#[test]
fn test_phi_seal_second_incoming_mismatch_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let entry = fb.insert_block().unwrap();
    let other = fb.append("other").unwrap();

    // A matching first edge then a mismatching second: `add_incoming` stays
    // chainable, so the mismatch must be latched and surfaced at `seal`. A
    // check that only looked at the latest edge, or only at the first, misses
    // one of these two orders.
    let mut phi = fb.phi_seal(i64t, "p").unwrap();
    phi.add_incoming(i64t.const_zero(), entry).add_incoming(
        ctx.types()
            .int(IntBits::B32)
            .const_bits(1, SignFill::Zeroed),
        other,
    );

    assert!(
        matches!(phi.seal(), Err(IrError::Shape { invariant: m, .. }) if m == PHI_TYPE_MISMATCH)
    );
}

#[test]
fn test_phi_seal_mismatch_then_match_still_seals_as_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let entry = fb.insert_block().unwrap();
    let other = fb.append("other").unwrap();

    // Mirror of the previous order: the bad edge comes first and a good one
    // follows. The latch must not be cleared by a later well-typed edge.
    let mut phi = fb.phi_seal(i64t, "p").unwrap();
    phi.add_incoming(
        ctx.types()
            .int(IntBits::B32)
            .const_bits(1, SignFill::Zeroed),
        entry,
    )
    .add_incoming(i64t.const_zero(), other);

    assert!(matches!(phi.seal(), Err(IrError::Shape { .. })));
}

#[test]
fn test_phi_seal_zero_incomings_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let phi = fb.phi_seal(ctx.types().int(IntBits::B64), "empty").unwrap();
    assert!(matches!(phi.seal(), Err(IrError::Shape { invariant: m, .. }) if m == PHI_EMPTY));
}

/// Both φ builders must refuse the same malformation with the same words: a
/// caller reading the diagnostic cannot be made to care which builder the
/// lowerer happened to use.
#[test]
fn test_phi_and_phi_seal_report_the_empty_case_identically() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let one_shot = fb.phi(i64t, &[], "p");
    let two_phase = fb.phi_seal(i64t, "p").unwrap().seal();

    match (one_shot, two_phase) {
        (Err(IrError::Shape { invariant: a, .. }), Err(IrError::Shape { invariant: b, .. })) => {
            assert_eq!(a, b, "one wording for one invariant");
            assert_eq!(a, PHI_EMPTY);
        }
        (a, b) => panic!("both forms must refuse an empty φ; got {a:?} / {b:?}"),
    }
}

/// Two edges from the *same* predecessor carrying *different* values is the
/// third malformed φ — LLVM's "PHI node has multiple entries for the same
/// basic block with different incoming values". It links and only `verify()`
/// rejects it, exactly like the two forms already guarded.
#[test]
fn test_phi_duplicate_predecessor_with_different_values_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let entry = fb.insert_block().unwrap();

    let r = fb.phi(
        i64t,
        &[
            (i64t.const_bits(1, SignFill::Zeroed).into(), entry),
            (i64t.const_bits(2, SignFill::Zeroed).into(), entry),
        ],
        "dup",
    );

    assert!(matches!(r, Err(IrError::Shape { invariant: m, .. }) if m == PHI_DUPLICATE_PRED));
}

/// The same block twice with the *same* value is legal — LLVM wants one
/// entry per predecessor edge, so a block reached by two edges of a `switch`
/// appears twice. The duplicate guard must not reject it.
#[test]
fn test_phi_duplicate_predecessor_with_equal_values_is_accepted() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let entry = fb.insert_block().unwrap();
    let merge = fb.append("merge").unwrap();

    // Two edges entry → merge, spelled as a conditional branch to the same
    // destination: the shape LLVM prints as one φ entry per edge.
    let p = f.param(0).and_then(Value::as_int).unwrap();
    let cond = fb
        .int_compare(IntCmp::Ne, p, i64t.const_zero(), "c")
        .unwrap();
    fb.cond_br(cond, merge, merge).unwrap();
    fb.position(merge);

    let same = i64t.const_bits(7, SignFill::Zeroed);
    let joined = fb
        .phi(i64t, &[(same.into(), entry), (same.into(), entry)], "j")
        .expect("one value, one predecessor, two edges: valid IR");

    fb.ret(Some(joined)).unwrap();
    assert_valid!(module);
}

/// The two-phase builder carries the same duplicate guard: the edges arrive
/// one at a time, so the conflict is latched and surfaced at `seal`.
#[test]
fn test_phi_seal_duplicate_predecessor_with_different_values_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let entry = fb.insert_block().unwrap();

    let mut phi = fb.phi_seal(i64t, "dup").unwrap();
    phi.add_incoming(i64t.const_bits(1, SignFill::Zeroed), entry)
        .add_incoming(i64t.const_bits(2, SignFill::Zeroed), entry);

    assert!(
        matches!(phi.seal(), Err(IrError::Shape { invariant: m, .. }) if m == PHI_DUPLICATE_PRED)
    );
}

/// A conflict on one predecessor must not be cleared by a well-formed edge
/// from another block arriving after it — the latch mirrors `type_mismatch`.
#[test]
fn test_phi_seal_duplicate_then_distinct_predecessor_still_seals_as_an_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let entry = fb.insert_block().unwrap();
    let other = fb.append("other").unwrap();

    let mut phi = fb.phi_seal(i64t, "dup").unwrap();
    phi.add_incoming(i64t.const_bits(1, SignFill::Zeroed), entry)
        .add_incoming(i64t.const_bits(2, SignFill::Zeroed), entry)
        .add_incoming(i64t.const_bits(3, SignFill::Zeroed), other);

    assert!(
        matches!(phi.seal(), Err(IrError::Shape { invariant: m, .. }) if m == PHI_DUPLICATE_PRED)
    );
}

/// The two-phase builder accepts the legal repeat too: same block, same
/// value, twice.
#[test]
fn test_phi_seal_duplicate_predecessor_with_equal_values_seals() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();
    let entry = fb.insert_block().unwrap();

    let same = i64t.const_bits(7, SignFill::Zeroed);
    let mut phi = fb.phi_seal(i64t, "same").unwrap();
    phi.add_incoming(same, entry).add_incoming(same, entry);

    assert!(
        phi.seal().is_ok(),
        "repeating one predecessor edge with the same value is valid IR"
    );
}
