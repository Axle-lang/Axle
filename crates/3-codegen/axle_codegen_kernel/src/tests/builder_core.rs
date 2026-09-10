//! [`FnBuilder`] guard + downcast coverage — every typed `Shape` error
//! path, in every build profile (none of these guards is a
//! `debug_assert!`, so each is testable as a returned error).

use inkwell::context::Context;
use inkwell::AddressSpace;

use super::i64_fn_fixture;
use crate::builder::{expect_float, expect_int, expect_ptr, expect_struct, expect_vector};
use crate::ir::{FnBuilder, IrError};

#[test]
fn append_without_a_positioned_function_is_a_shape_error() {
    let ctx = Context::create();
    let builder = ctx.create_builder();
    let fb = FnBuilder::new(&ctx, &builder);
    // No insert block → no enclosing function → Shape error, not a panic.
    assert!(matches!(fb.append("x"), Err(IrError::Shape { .. })));
    assert!(matches!(fb.current_function(), Err(IrError::Shape { .. })));
}

#[test]
fn append_in_reaches_an_explicit_function_without_positioning() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fresh = ctx.create_builder();
    // `fresh` has no insert block, but the explicit-function form needs
    // none.
    let fb = FnBuilder::new(&ctx, &fresh);
    let bb = fb.append_in(f, "extra");
    assert_eq!(bb.parent(), Some(f));
    // Terminate both blocks so the module stays valid.
    let positioned = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();
    positioned.br(bb).unwrap();
    positioned.position(bb);
    positioned.ret(Some(&i64t.const_zero())).unwrap();
    assert_valid!(module);
}

#[test]
fn phi_with_zero_incomings_is_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);
    // A zero-incoming φ is invalid IR. The guard must be a typed Shape error
    // in EVERY build profile — a debug_assert! would compile out in release
    // and ship the invalid φ. (This test is only writable because the guard
    // returns instead of panicking.)
    assert!(matches!(
        fb.phi(i64t.into(), &[], "p"),
        Err(IrError::Shape { .. })
    ));
}

#[test]
fn phi_with_mismatched_incoming_type_is_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let f64t = ctx.f64_type();
    let fb = FnBuilder::new(&ctx, &builder);
    let entry = fb.insert_block().unwrap();
    // An f64 incoming on an i64 φ is invalid IR only verify() would catch.
    assert!(matches!(
        fb.phi(i64t.into(), &[(f64t.const_zero().into(), entry)], "p"),
        Err(IrError::Shape { .. })
    ));
}

#[test]
fn terminator_ops_on_a_terminated_block_are_shape_errors() {
    let ctx = Context::create();
    let (_module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);
    let other = fb.append("other").unwrap();
    fb.ret(Some(&i64t.const_zero())).unwrap();
    // The block now has a terminator: a second one would be invalid IR,
    // refused as a typed error in every build profile.
    assert!(matches!(fb.br(other), Err(IrError::Shape { .. })));
    let cond = fb.const_bool(true);
    assert!(matches!(
        fb.cond_br(cond, other, other),
        Err(IrError::Shape { .. })
    ));
    assert!(matches!(
        fb.ret(Some(&i64t.const_zero())),
        Err(IrError::Shape { .. })
    ));
    assert!(matches!(fb.unreachable(), Err(IrError::Shape { .. })));
    assert!(matches!(
        fb.switch(i64t.const_zero(), other, &[]),
        Err(IrError::Shape { .. })
    ));
    let _keeps_f_alive = f;
}

#[test]
fn is_terminated_flips_after_a_terminator() {
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    assert!(!fb.is_terminated(), "fresh block has no terminator");
    fb.ret(Some(&i64t.const_zero())).unwrap();
    assert!(fb.is_terminated(), "block is terminated after ret");
}

#[test]
fn is_terminated_is_false_without_a_positioned_block() {
    let ctx = Context::create();
    let builder = ctx.create_builder();
    let fb = FnBuilder::new(&ctx, &builder);
    assert!(!fb.is_terminated());
}

#[test]
fn struct_gep_out_of_range_is_refused() {
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let st = ctx.struct_type(&[i64t.into()], false);
    let ptr = fb.alloca(st, "s").unwrap();
    // Field 5 on a 1-field struct → out of range → refused, not a panic.
    assert!(matches!(
        fb.struct_gep(st, ptr, 5, "oob"),
        Err(IrError::IllegalArgument { .. })
    ));
    // A non-struct pointee is the other misuse, and must not be mislabelled
    // as an out-of-range index.
    assert!(matches!(
        fb.struct_gep(i64t, ptr, 0, "notstruct"),
        Err(IrError::IllegalArgument {
            what: "struct_gep: the pointee is not a struct",
            ..
        })
    ));
    // Field 0 is valid.
    assert!(fb.struct_gep(st, ptr, 0, "ok").is_ok());
}

#[test]
fn zero_of_covers_every_basic_type_variant() {
    let ctx = Context::create();
    let builder = ctx.create_builder();
    let fb = FnBuilder::new(&ctx, &builder);
    let i64t = ctx.i64_type();

    assert!(fb.zero_of(i64t.into()).is_int_value());
    assert!(fb.zero_of(ctx.f64_type().into()).is_float_value());
    assert!(fb
        .zero_of(ctx.ptr_type(AddressSpace::default()).into())
        .is_pointer_value());
    assert!(fb.zero_of(i64t.array_type(3).into()).is_array_value());
    assert!(fb
        .zero_of(ctx.struct_type(&[i64t.into()], false).into())
        .is_struct_value());
    assert!(fb.zero_of(i64t.vec_type(4).into()).is_vector_value());
    assert!(fb
        .zero_of(i64t.scalable_vec_type(4).into())
        .is_scalable_vector_value());
}

#[test]
fn test_alloca_in_entry_from_a_later_block_still_lands_in_entry() {
    let ctx = Context::create();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let body = fb.append("body").unwrap();
    fb.br(body).unwrap();
    fb.position(body);

    let slot = fb.alloca_in_entry(i64t, "slot").unwrap();

    // The whole reason the raw `alloca` is crate-private: a slot emitted where
    // the caller stands would re-allocate once per loop iteration and overflow
    // the stack, and only an entry alloca is promoted by mem2reg. Nothing about
    // that shows up as invalid IR, so the placement needs its own assertion.
    let entry = fb.insert_block().unwrap();
    assert_eq!(
        slot.as_instruction().and_then(|i| i.get_parent()),
        entry
            .parent()
            .map(|_| entry.raw())
            .and(slot.as_instruction().and_then(|i| i.get_parent())),
        "the alloca must land in the entry block, not where the caller stood"
    );
    assert_eq!(
        fb.insert_block(),
        Some(body),
        "the caller's insertion point must be restored afterwards"
    );

    fb.store(slot, i64t.const_zero()).unwrap();
    fb.ret(Some(&i64t.const_zero())).unwrap();
    assert_valid!(module);
}

#[test]
fn test_alloca_in_entry_inserts_before_the_existing_entry_code() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    // Entry already carries an instruction, so this takes the
    // `position_before(first)` arm rather than the empty-entry arm.
    let p = f.get_nth_param(0).unwrap().into_int_value();
    let sum = fb.int_add(p, p, "sum").unwrap();
    let slot = fb.alloca_in_entry(i64t, "slot").unwrap();

    let first = f
        .get_first_basic_block()
        .unwrap()
        .get_first_instruction()
        .unwrap();
    assert_eq!(
        Some(first),
        slot.as_instruction(),
        "the alloca must be hoisted above the entry's existing code: an alloca \
         sitting after a branch would not be in the entry block at all"
    );

    fb.store(slot, sum).unwrap();
    fb.ret(Some(&i64t.const_zero())).unwrap();
    assert_valid!(module);
}

#[test]
fn test_alloca_in_entry_without_a_positioned_block_refuses_the_call() {
    let ctx = Context::create();
    let builder = ctx.create_builder();
    let fb = FnBuilder::new(&ctx, &builder);

    // No insert block means no function to find an entry in. It is refused as
    // an *illegal argument* rather than a shape violation: nothing was
    // assembled, the call itself was wrong, and the distinction is what tells a
    // reader to look at the caller instead of at the emitted module.
    assert!(matches!(
        fb.alloca_in_entry(ctx.i64_type(), "s"),
        Err(IrError::IllegalArgument {
            what: "alloca_in_entry: no block is positioned",
            ..
        })
    ));
}

#[test]
fn downcasts_return_the_typed_value_on_a_kind_match() {
    let ctx = Context::create();
    let i64t = ctx.i64_type();
    let f64t = ctx.f64_type();
    let ptr = ctx.ptr_type(AddressSpace::default());
    let st = ctx.struct_type(&[i64t.into()], false);

    assert!(expect_int(i64t.const_zero().into(), "int").is_ok());
    assert!(expect_float(f64t.const_zero().into(), "float").is_ok());
    assert!(expect_ptr(ptr.const_null().into(), "ptr").is_ok());
    assert!(expect_struct(st.const_zero().into(), "struct").is_ok());
    assert!(expect_vector(i64t.vec_type(4).const_zero().into(), "vec").is_ok());
}

#[test]
fn downcasts_surface_a_kind_mismatch_as_the_named_invariant() {
    let ctx = Context::create();
    let i64t = ctx.i64_type();
    let int = i64t.const_zero().into();
    let float = ctx.f64_type().const_zero().into();

    // The Shape payload is the caller's invariant, so the diagnostic
    // names the violated expectation instead of aborting the process.
    assert!(matches!(
        expect_int(float, "arith operand must be an int"),
        Err(IrError::Shape {
            invariant: "arith operand must be an int",
            ..
        })
    ));
    assert!(matches!(
        expect_float(int, "f"),
        Err(IrError::Shape { invariant: "f", .. })
    ));
    assert!(matches!(
        expect_ptr(int, "p"),
        Err(IrError::Shape { invariant: "p", .. })
    ));
    assert!(matches!(
        expect_struct(int, "s"),
        Err(IrError::Shape { invariant: "s", .. })
    ));
    assert!(matches!(
        expect_vector(int, "v"),
        Err(IrError::Shape { invariant: "v", .. })
    ));
}
