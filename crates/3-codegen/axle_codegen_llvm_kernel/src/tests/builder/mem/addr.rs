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

use axle_common::IntBits;

use crate::bounds::{GuardLabels, InBounds, IndexProof, SplitLabels};
use crate::ir::{Addr, Context, ElemGep, IrError};
use crate::tests::i64_fn_fixture;
use crate::types::{array_type_of, Packing, StructRepr};
use crate::widths::SignFill;

/// The names both guard tests emit under.
pub(in crate::tests) const GUARD_LABELS: GuardLabels<'static> = GuardLabels {
    compare: "oob.cmp",
    split: SplitLabels {
        abort_block: "oob.panic",
        ok_block: "oob.ok",
    },
    abort_call: "oob.call",
};

/// The shape a `T | null` over a value payload takes.
pub(in crate::tests) fn tagged_pair(ctx: &Context) -> StructRepr<'_> {
    ctx.types().struct_of(
        &[
            ctx.types().bool().into(),
            ctx.types().int(IntBits::B8).into(),
        ],
        Packing::Padded,
    )
}

#[test]
fn test_struct_gep_reports_the_field_type_not_the_struct() {
    let ctx = Context::new();
    let (_m, b, _f) = i64_fn_fixture(&ctx);
    let fb = b.ir();
    let st = tagged_pair(&ctx);
    let slot = fb.alloca_in_entry(st, "slot").unwrap();

    let flag = fb.struct_gep(st, slot, 0, "flag").unwrap();
    let value = fb.struct_gep(st, slot, 1, "value").unwrap();
    assert_eq!(flag.holds(), ctx.types().bool().into());
    assert_eq!(value.holds(), ctx.types().int(IntBits::B8).into());
}

#[test]
fn test_struct_gep_refuses_an_index_the_struct_has_no_field_at() {
    let ctx = Context::new();
    let (_m, b, _f) = i64_fn_fixture(&ctx);
    let fb = b.ir();
    let st = tagged_pair(&ctx);
    let slot = fb.alloca_in_entry(st, "slot").unwrap();

    assert!(matches!(
        fb.struct_gep(st, slot, 7, "oob"),
        Err(IrError::IllegalArgument { .. })
    ));
}

/// The miscompile, in one assertion: the payload's own type is *not* the
/// pair's, and storing it at the pair's address must be refused.
#[test]
fn test_store_at_refuses_a_payload_where_the_tagged_pair_is_held() {
    let ctx = Context::new();
    let (_m, b, _f) = i64_fn_fixture(&ctx);
    let fb = b.ir();
    let st = tagged_pair(&ctx);
    let slot = fb.alloca_in_entry(st, "slot").unwrap();
    let pair_addr = Addr::assume(slot, st);

    let bare = ctx.types().int(IntBits::B8).const_bits(7, SignFill::Zeroed);
    assert!(matches!(
        fb.store_at(pair_addr, bare),
        Err(IrError::IllegalArgument { .. })
    ));
}

#[test]
fn test_store_at_accepts_the_type_the_address_holds() {
    let ctx = Context::new();
    let (_m, b, _f) = i64_fn_fixture(&ctx);
    let fb = b.ir();
    let st = tagged_pair(&ctx);
    let slot = fb.alloca_in_entry(st, "slot").unwrap();

    let payload = fb.struct_gep(st, slot, 1, "value").unwrap();
    assert!(fb
        .store_at(
            payload,
            ctx.types().int(IntBits::B8).const_bits(7, SignFill::Zeroed)
        )
        .is_ok());
}

/// A read cannot ask for a width the slot does not have, because it does not
/// get to ask: the type is the address's.
#[test]
fn test_load_at_reads_the_type_the_address_holds() {
    let ctx = Context::new();
    let (_m, b, _f) = i64_fn_fixture(&ctx);
    let fb = b.ir();
    let st = tagged_pair(&ctx);
    let slot = fb.alloca_in_entry(st, "slot").unwrap();

    let payload = fb.struct_gep(st, slot, 1, "value").unwrap();
    let v = fb.load_at(payload, "v").unwrap();
    assert_eq!(v.repr(), ctx.types().int(IntBits::B8).into());
}

/// An inline `[N x T]` is walked with `[0, i]`, so the address lands on `T` —
/// not on the array. Reporting the array type here would make every element
/// store a refusal and every element load the wrong width.
#[test]
fn test_element_addr_on_an_inline_array_lands_on_the_element() {
    let ctx = Context::new();
    let (_m, b, _f) = i64_fn_fixture(&ctx);
    let fb = b.ir();
    let arr = array_type_of(ctx.types().int(IntBits::B32), 4).expect("the count fits LLVM");
    let slot = fb.alloca_in_entry(arr, "buf").unwrap();
    let one = ctx
        .types()
        .int(IntBits::B64)
        .const_bits(1, SignFill::Zeroed);

    let proof = IndexProof::Bounded(
        InBounds::from_const_bound(one, 4).expect("1 < 4, and the kernel checks it"),
    );
    let elem = fb
        .element_addr(ElemGep::Inline(arr), slot, one, proof, "e")
        .unwrap();
    assert_eq!(elem.holds(), ctx.types().int(IntBits::B32).into());
    assert!(fb
        .store_at(
            elem,
            ctx.types()
                .int(IntBits::B32)
                .const_bits(5, SignFill::Zeroed)
        )
        .is_ok());
}

#[test]
fn test_element_addr_on_a_flat_buffer_lands_on_the_element() {
    let ctx = Context::new();
    let (_m, b, _f) = i64_fn_fixture(&ctx);
    let fb = b.ir();
    let arr = array_type_of(ctx.types().int(IntBits::B32), 4).expect("the count fits LLVM");
    let slot = fb.alloca_in_entry(arr, "buf").unwrap();
    let one = ctx
        .types()
        .int(IntBits::B64)
        .const_bits(1, SignFill::Zeroed);

    let proof = IndexProof::Bounded(
        InBounds::from_const_bound(one, 4).expect("1 < 4, and the kernel checks it"),
    );
    let elem = fb
        .element_addr(
            ElemGep::Flat(ctx.types().int(IntBits::B32).into()),
            slot,
            one,
            proof,
            "e",
        )
        .unwrap();
    assert_eq!(elem.holds(), ctx.types().int(IntBits::B32).into());
}

// ── the in-bounds evidence, and the checked header ───────────────────────
