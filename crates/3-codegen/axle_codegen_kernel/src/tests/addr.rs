//! [`Addr`] — the address that knows what it holds, and the store that
//! refuses anything else.
//!
//! A pointer carries no pointee type, so `store v, ptr` is well-formed IR
//! whatever `v` is: storing an `i8` into a slot laid out `{ i1, i8 }` writes
//! one byte at the field's base, leaves the rest as it was, and the program
//! answers wrongly with nothing refused and nothing faulted. `module.verify()`
//! does not see it either — the IR is valid. So these tests assert the
//! *refusal*, which is the only thing that can catch it, and the type an
//! address reports, which is what the refusal is measured against.
//!
//! The `{ i1, i8 }` shape is not an invented one: it is what a `T | null` over
//! a value payload lowers to, and storing a bare `i8` into it is the miscompile
//! this pair was written for.

use super::i64_fn_fixture;
use crate::{Addr, ElemGep, FnBuilder, InBounds, IndexAbort, IndexGuardLabels, IrError};

/// The names both guard tests emit under.
const GUARD_LABELS: IndexGuardLabels<'static> = IndexGuardLabels {
    compare: "oob.cmp",
    abort_block: "oob.panic",
    ok_block: "oob.ok",
    abort_call: "oob.call",
};
use inkwell::context::Context;
use inkwell::types::BasicType;

/// The shape a `T | null` over a value payload takes.
fn tagged_pair(ctx: &Context) -> inkwell::types::StructType<'_> {
    ctx.struct_type(&[ctx.bool_type().into(), ctx.i8_type().into()], false)
}

#[test]
fn test_field_addr_reports_the_field_type_not_the_struct() {
    let ctx = Context::create();
    let (_m, b, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &b);
    let st = tagged_pair(&ctx);
    let slot = fb.alloca_in_entry(st.as_basic_type_enum(), "slot").unwrap();

    let flag = fb.field_addr(st, slot, 0, "flag").unwrap();
    let value = fb.field_addr(st, slot, 1, "value").unwrap();
    assert_eq!(flag.holds(), ctx.bool_type().as_basic_type_enum());
    assert_eq!(value.holds(), ctx.i8_type().as_basic_type_enum());
}

#[test]
fn test_field_addr_refuses_an_index_the_struct_has_no_field_at() {
    let ctx = Context::create();
    let (_m, b, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &b);
    let st = tagged_pair(&ctx);
    let slot = fb.alloca_in_entry(st.as_basic_type_enum(), "slot").unwrap();

    assert!(matches!(
        fb.field_addr(st, slot, 7, "oob"),
        Err(IrError::IllegalArgument { .. })
    ));
}

/// The miscompile, in one assertion: the payload's own type is *not* the
/// pair's, and storing it at the pair's address must be refused.
#[test]
fn test_store_at_refuses_a_payload_where_the_tagged_pair_is_held() {
    let ctx = Context::create();
    let (_m, b, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &b);
    let st = tagged_pair(&ctx);
    let slot = fb.alloca_in_entry(st.as_basic_type_enum(), "slot").unwrap();
    let pair_addr = Addr::assume(slot, st.as_basic_type_enum());

    let bare = ctx.i8_type().const_int(7, false);
    assert!(matches!(
        fb.store_at(pair_addr, bare),
        Err(IrError::IllegalArgument { .. })
    ));
}

#[test]
fn test_store_at_accepts_the_type_the_address_holds() {
    let ctx = Context::create();
    let (_m, b, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &b);
    let st = tagged_pair(&ctx);
    let slot = fb.alloca_in_entry(st.as_basic_type_enum(), "slot").unwrap();

    let payload = fb.field_addr(st, slot, 1, "value").unwrap();
    assert!(fb
        .store_at(payload, ctx.i8_type().const_int(7, false))
        .is_ok());
}

/// A read cannot ask for a width the slot does not have, because it does not
/// get to ask: the type is the address's.
#[test]
fn test_load_at_reads_the_type_the_address_holds() {
    let ctx = Context::create();
    let (_m, b, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &b);
    let st = tagged_pair(&ctx);
    let slot = fb.alloca_in_entry(st.as_basic_type_enum(), "slot").unwrap();

    let payload = fb.field_addr(st, slot, 1, "value").unwrap();
    let v = fb.load_at(payload, "v").unwrap();
    assert_eq!(v.get_type(), ctx.i8_type().as_basic_type_enum());
}

/// An inline `[N x T]` is walked with `[0, i]`, so the address lands on `T` —
/// not on the array. Reporting the array type here would make every element
/// store a refusal and every element load the wrong width.
#[test]
fn test_element_addr_on_an_inline_array_lands_on_the_element() {
    let ctx = Context::create();
    let (_m, b, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &b);
    let arr = ctx.i32_type().array_type(4);
    let slot = fb.alloca_in_entry(arr.as_basic_type_enum(), "buf").unwrap();
    let one = ctx.i64_type().const_int(1, false);

    let proof = InBounds::assume_static("a constant 1 into a four-element array");
    let elem = fb
        .element_addr(ElemGep::Inline(arr), slot, one, proof, "e")
        .unwrap();
    assert_eq!(elem.holds(), ctx.i32_type().as_basic_type_enum());
    assert!(fb
        .store_at(elem, ctx.i32_type().const_int(5, false))
        .is_ok());
}

#[test]
fn test_element_addr_on_a_flat_buffer_lands_on_the_element() {
    let ctx = Context::create();
    let (_m, b, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &b);
    let arr = ctx.i32_type().array_type(4);
    let slot = fb.alloca_in_entry(arr.as_basic_type_enum(), "buf").unwrap();
    let one = ctx.i64_type().const_int(1, false);

    let proof = InBounds::assume_static("a constant 1 into a four-element allocation");
    let elem = fb
        .element_addr(
            ElemGep::Flat(ctx.i32_type().as_basic_type_enum()),
            slot,
            one,
            proof,
            "e",
        )
        .unwrap();
    assert_eq!(elem.holds(), ctx.i32_type().as_basic_type_enum());
}

// ── the in-bounds evidence, and the checked header ───────────────────────

/// A constantly-false range compare guards nothing — two blocks, a branch and
/// a call on a path no execution takes, splitting the block the caller was
/// mid-way through. The evidence is still handed back, because a compare that
/// cannot be true *is* a proof.
#[test]
fn test_guard_index_folds_away_when_the_compare_cannot_be_true() {
    let ctx = Context::create();
    let (m, b, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &b);
    let panic_fn = m.add_function("abort", ctx.void_type().fn_type(&[], false), None);

    let idx = ctx.i64_type().const_int(1, false);
    let len = ctx.i64_type().const_int(4, false);
    let (_proof, br) = fb
        .guard_index(
            idx,
            len,
            GUARD_LABELS,
            IndexAbort {
                panic_fn,
                args: &[],
            },
        )
        .unwrap();

    assert!(br.is_none(), "a folded compare emits no branch");
    assert_eq!(
        f.count_basic_blocks(),
        1,
        "and no blocks: the caller keeps the one it was in"
    );
}

/// The guard's shape: a compare, a branch, and an abort path ending in
/// `unreachable` — which is what makes the index in range on every path a
/// caller can observe, and so what the evidence stands on.
#[test]
fn test_guard_index_emits_the_branch_and_leaves_the_builder_on_the_ok_path() {
    let ctx = Context::create();
    let (m, b, f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &b);
    let panic_fn = m.add_function("abort", ctx.void_type().fn_type(&[], false), None);

    let idx = f.get_first_param().unwrap().into_int_value();
    let len = ctx.i64_type().const_int(4, false);
    let (_proof, br) = fb
        .guard_index(
            idx,
            len,
            GUARD_LABELS,
            IndexAbort {
                panic_fn,
                args: &[],
            },
        )
        .unwrap();
    assert!(br.is_some(), "a runtime compare emits a branch to annotate");

    // The builder continues in the ok block, so what follows is reachable.
    fb.ret(Some(&ctx.i64_type().const_zero())).unwrap();
    let ir = m.print_to_string().to_string();
    assert!(
        ir.contains("icmp uge"),
        "one unsigned compare covers both ends"
    );
    assert!(
        ir.contains("unreachable"),
        "the out-of-range path ends there"
    );
}

/// The header check is the whole reason `header_slot` is safe where a bare
/// byte offset is not: an offset outside the declared header would read the
/// bytes before the allocation, so it is refused rather than emitted.
#[test]
fn test_header_slot_refuses_an_offset_outside_the_declared_header() {
    let ctx = Context::create();
    let (_m, b, _f) = i64_fn_fixture(&ctx);
    let fb = FnBuilder::new(&ctx, &b);
    let payload = fb
        .alloca_in_entry(ctx.i64_type().as_basic_type_enum(), "buf")
        .unwrap();
    let i64_ty = ctx.i64_type().as_basic_type_enum();

    // One byte past an 8-byte header.
    assert!(matches!(
        fb.header_slot(payload, 8, -9, i64_ty, "slot"),
        Err(IrError::IllegalArgument { .. })
    ));
    // Forward is the payload, not the header.
    assert!(matches!(
        fb.header_slot(payload, 8, 0, i64_ty, "slot"),
        Err(IrError::IllegalArgument { .. })
    ));
    // And what a string's length header actually is.
    assert!(fb.header_slot(payload, 8, -8, i64_ty, "slot").is_ok());
}
