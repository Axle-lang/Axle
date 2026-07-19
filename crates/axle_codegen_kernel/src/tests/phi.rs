//! φ well-formedness — both the one-shot [`FnBuilder::phi`] and the
//! two-phase [`PhiSeal`](crate::PhiSeal).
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

use super::i64_fn_fixture;
use crate::{FnBuilder, IrError};
use inkwell::context::Context;
use inkwell::types::BasicTypeEnum;

#[test]
fn test_phi_two_matching_incomings_joins_the_branches() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let then_bb = fb.append("then").unwrap();
    let else_bb = fb.append("else").unwrap();
    let merge = fb.append("merge").unwrap();
    let p = f.get_nth_param(0).unwrap().into_int_value();
    let cond = fb
        .int_compare(inkwell::IntPredicate::NE, p, i64t.const_zero(), "c")
        .unwrap();
    fb.cond_br(cond, then_bb, else_bb).unwrap();
    for bb in [then_bb, else_bb] {
        fb.position(bb);
        fb.br(merge).unwrap();
    }

    fb.position(merge);
    let joined = fb
        .phi(
            i64t.into(),
            &[
                (i64t.const_int(10, false).into(), then_bb),
                (i64t.const_int(20, false).into(), else_bb),
            ],
            "j",
        )
        .unwrap();

    let want: BasicTypeEnum = i64t.into();
    assert_eq!(joined.get_type(), want, "the φ carries the type asked for");
    fb.ret(Some(&joined)).unwrap();
    assert_valid!(module);
}

#[test]
fn test_phi_second_incoming_mismatch_is_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);
    let entry = f.get_first_basic_block().unwrap();

    // The first incoming matches and the second does not. A guard that only
    // inspected `incomings[0]` would wave this through into invalid IR.
    let r = fb.phi(
        i64t.into(),
        &[
            (i64t.const_zero().into(), entry),
            (ctx.f64_type().const_zero().into(), entry),
        ],
        "p",
    );
    assert!(matches!(
        r,
        Err(IrError::Shape(
            "phi(): an incoming value's type differs from the φ type"
        ))
    ));
}

#[test]
fn test_phi_same_width_different_kind_incoming_is_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);
    let entry = f.get_first_basic_block().unwrap();

    // i64 and f64 are both 64 bits wide: a guard comparing bit widths rather
    // than LLVM types would accept this, and the φ would be invalid IR.
    let r = fb.phi(
        ctx.i64_type().into(),
        &[(ctx.f64_type().const_zero().into(), entry)],
        "p",
    );
    assert!(matches!(r, Err(IrError::Shape(_))));
}

#[test]
fn test_phi_seal_hands_back_the_same_node_the_body_read() {
    let ctx = Context::create();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);
    let entry = f.get_first_basic_block().unwrap();

    let mut phi = fb.phi_seal(i64t, "induction").unwrap();
    // The loop-header contract: the body reads the value before the back-edge
    // predecessor exists.
    let early = phi.value();
    let want: BasicTypeEnum = i64t.into();
    assert_eq!(
        early.get_type(),
        want,
        "the pre-seal value is already typed, so the body can use it"
    );

    phi.add_incoming(&i64t.const_zero(), entry);
    let sealed = phi.seal().unwrap();
    assert_eq!(
        sealed, early,
        "seal must return the very node the body read: a rebuilt φ would split \
         the induction variable in two and miscompile the loop"
    );
}

#[test]
fn test_phi_seal_two_matching_incomings_seals_to_the_phi_type() {
    let ctx = Context::create();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);
    let entry = f.get_first_basic_block().unwrap();
    let other = fb.append("other").unwrap();

    let mut phi = fb.phi_seal(i64t, "p").unwrap();
    phi.add_incoming(&i64t.const_zero(), entry)
        .add_incoming(&i64t.const_int(1, false), other);
    let sealed = phi.seal().unwrap();

    let want: BasicTypeEnum = i64t.into();
    assert_eq!(sealed.get_type(), want);
}

#[test]
fn test_phi_seal_second_incoming_mismatch_is_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);
    let entry = f.get_first_basic_block().unwrap();
    let other = fb.append("other").unwrap();

    // A matching first edge then a mismatching second: `add_incoming` stays
    // chainable, so the mismatch must be latched and surfaced at `seal`. A
    // check that only looked at the latest edge, or only at the first, misses
    // one of these two orders.
    let mut phi = fb.phi_seal(i64t, "p").unwrap();
    phi.add_incoming(&i64t.const_zero(), entry)
        .add_incoming(&ctx.i32_type().const_int(1, false), other);

    assert!(matches!(
        phi.seal(),
        Err(IrError::Shape(
            "phi sealed with an incoming value whose type differs from the φ type"
        ))
    ));
}

#[test]
fn test_phi_seal_mismatch_then_match_still_seals_as_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);
    let entry = f.get_first_basic_block().unwrap();
    let other = fb.append("other").unwrap();

    // Mirror of the previous order: the bad edge comes first and a good one
    // follows. The latch must not be cleared by a later well-typed edge.
    let mut phi = fb.phi_seal(i64t, "p").unwrap();
    phi.add_incoming(&ctx.i32_type().const_int(1, false), entry)
        .add_incoming(&i64t.const_zero(), other);

    assert!(matches!(phi.seal(), Err(IrError::Shape(_))));
}

#[test]
fn test_phi_seal_zero_incomings_is_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &builder);

    let phi = fb.phi_seal(ctx.i64_type(), "empty").unwrap();
    assert!(matches!(
        phi.seal(),
        Err(IrError::Shape(
            "phi sealed with zero incoming edges (an empty φ is invalid IR)"
        ))
    ));
}
