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

use super::i64_fn_fixture;
use crate::bounds::{GuardAbort, GuardLabels, InBounds, IndexProof, SplitLabels};
use crate::calls::{CallArgs, FnParams};
use crate::ir::{Addr, Context, ElemGep, IrError, Value};
use crate::types::{array_type_of, Packing, StructRepr};
use crate::widths::SignFill;

/// The names both guard tests emit under.
const GUARD_LABELS: GuardLabels<'static> = GuardLabels {
    compare: "oob.cmp",
    split: SplitLabels {
        abort_block: "oob.panic",
        ok_block: "oob.ok",
    },
    abort_call: "oob.call",
};

/// The shape a `T | null` over a value payload takes.
fn tagged_pair(ctx: &Context) -> StructRepr<'_> {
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

/// A constantly-false range compare guards nothing — two blocks, a branch and
/// a call on a path no execution takes, splitting the block the caller was
/// mid-way through. The evidence is still handed back, because a compare that
/// cannot be true *is* a proof.
#[test]
fn test_guard_index_folds_away_when_the_compare_cannot_be_true() {
    let ctx = Context::new();
    let (m, b, f) = i64_fn_fixture(&ctx);
    let fb = b.ir();
    let panic_fn = m.declare_function("abort", FnParams::new().fn_type_void(ctx.types()), None);

    let idx = ctx
        .types()
        .int(IntBits::B64)
        .const_bits(1, SignFill::Zeroed);
    let len = ctx
        .types()
        .int(IntBits::B64)
        .const_bits(4, SignFill::Zeroed);
    let emitted = fb
        .guard_index(
            idx,
            len,
            GUARD_LABELS,
            GuardAbort {
                panic_fn,
                args: &CallArgs::new(),
            },
        )
        .unwrap();

    assert!(emitted.branch.is_none(), "a folded compare emits no branch");
    assert_eq!(
        f.block_count(),
        1,
        "and no blocks: the caller keeps the one it was in"
    );
}

/// The guard's shape: a compare, a branch, and an abort path ending in
/// `unreachable` — which is what makes the index in range on every path a
/// caller can observe, and so what the evidence stands on.
#[test]
fn test_guard_index_emits_the_branch_and_leaves_the_builder_on_the_ok_path() {
    let ctx = Context::new();
    let (m, b, f) = i64_fn_fixture(&ctx);
    let fb = b.ir();
    let panic_fn = m.declare_function("abort", FnParams::new().fn_type_void(ctx.types()), None);

    let idx = f
        .param(0)
        .and_then(Value::as_int)
        .expect("the fixture takes one i64");
    let len = ctx
        .types()
        .int(IntBits::B64)
        .const_bits(4, SignFill::Zeroed);
    let emitted = fb
        .guard_index(
            idx,
            len,
            GUARD_LABELS,
            GuardAbort {
                panic_fn,
                args: &CallArgs::new(),
            },
        )
        .unwrap();
    assert!(
        emitted.branch.is_some(),
        "a runtime compare emits a branch to annotate"
    );

    // The builder continues in the ok block, so what follows is reachable.
    fb.ret(Some(ctx.types().int(IntBits::B64).const_zero().into()))
        .unwrap();
    let ir = m.ir_text();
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
    let ctx = Context::new();
    let (_m, b, _f) = i64_fn_fixture(&ctx);
    let fb = b.ir();
    let payload = fb
        .alloca_in_entry(ctx.types().int(IntBits::B64), "buf")
        .unwrap();
    let i64_ty = ctx.types().int(IntBits::B64).into();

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

// ── the promise, and the absence of one ──────────────────────────────────

/// No proof, no promise. `IndexProof::Unbounded` routes to the GEP that makes
/// no claim, so an index nothing bounds cannot reach the `inbounds` keyword.
///
/// This is the whole of the mechanism: `inbounds` on an index that can leave
/// the allocation lets LLVM fold against a range nobody established, including
/// deleting a bounds check further down — a clean trap becomes a wrong read.
/// The assertion is on the *absence* of the keyword, because that is the thing
/// a caller cannot restore by writing a convincing reason string.
#[test]
fn test_element_addr_without_a_proof_omits_the_inbounds_keyword() {
    let ctx = Context::new();
    let (module, b, _f) = i64_fn_fixture(&ctx);
    let fb = b.ir();
    let arr = array_type_of(ctx.types().int(IntBits::B32), 4).expect("the count fits LLVM");
    let slot = fb.alloca_in_entry(arr, "buf").unwrap();
    let idx = ctx
        .types()
        .int(IntBits::B64)
        .const_bits(7, SignFill::Zeroed);

    let elem = fb
        .element_addr(
            ElemGep::Flat(ctx.types().int(IntBits::B32).into()),
            slot,
            idx,
            IndexProof::Unbounded {
                because: "no length exists for this receiver",
            },
            "e",
        )
        .unwrap();
    assert_eq!(elem.holds(), ctx.types().int(IntBits::B32).into());
    let ir = module.ir_text();
    assert!(
        !ir.contains("inbounds"),
        "an unproven index must not carry the promise:\n{ir}"
    );
}

/// A proof is about **one** index. `guard_condition` mints one for any
/// condition a caller guarded — the narrowing window guard mints one for an
/// integer range check with no GEP near it — so a token with no identity could
/// be carried from there to an unrelated address and claim a bound nothing
/// established. The address refuses it.
#[test]
fn test_element_addr_refuses_evidence_minted_for_another_index() {
    let ctx = Context::new();
    let (_m, b, _f) = i64_fn_fixture(&ctx);
    let fb = b.ir();
    let arr = array_type_of(ctx.types().int(IntBits::B32), 4).expect("the count fits LLVM");
    let slot = fb.alloca_in_entry(arr, "buf").unwrap();
    let one = ctx
        .types()
        .int(IntBits::B64)
        .const_bits(1, SignFill::Zeroed);
    let two = ctx
        .types()
        .int(IntBits::B64)
        .const_bits(2, SignFill::Zeroed);

    let about_one = InBounds::from_const_bound(one, 4).expect("1 < 4");
    assert!(matches!(
        fb.element_addr(
            ElemGep::Flat(ctx.types().int(IntBits::B32).into()),
            slot,
            two,
            IndexProof::Bounded(about_one),
            "e",
        ),
        Err(IrError::IllegalArgument { .. })
    ));
}

/// The kernel's own door checks the bound instead of being told it: `4 < 4` is
/// refused, so a caller cannot mint a proof by naming a length that does not
/// cover the index.
#[test]
fn test_from_const_bound_refuses_an_index_the_length_does_not_cover() {
    let ctx = Context::new();
    let four = ctx
        .types()
        .int(IntBits::B64)
        .const_bits(4, SignFill::Zeroed);
    let three = ctx
        .types()
        .int(IntBits::B64)
        .const_bits(3, SignFill::Zeroed);
    assert!(InBounds::from_const_bound(four, 4).is_none());
    assert!(InBounds::from_const_bound(three, 4).is_some());
}

/// The entry slot answers an [`Addr`] whose pointee **is** the type it was
/// allocated at, so a later read cannot pick its own width.
///
/// `Addr::assume` at a call site is a claim about a slot somebody else made;
/// here the pairing is a fact, and that is the whole reason the door exists.
#[test]
fn test_slot_in_entry_carries_the_type_it_was_allocated_at() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i32t = ctx.types().int(IntBits::B32);

    let slot = fb.slot_in_entry(i32t, "probe").expect("an entry slot");

    assert_eq!(
        slot.holds(),
        i32t.into(),
        "the slot reports the type it was allocated at"
    );
    fb.store_at(slot, i32t.const_bits(7, SignFill::Zeroed))
        .expect("a store at the slot's own type");
    let read = fb.load_at(slot, "read").expect("a load at the same type");
    assert_eq!(read.repr(), i32t.into());

    fb.ret(Some(ctx.types().int(IntBits::B64).const_zero().into()))
        .expect("the function returns");
    assert_valid!(module);
}

/// The slot lands in the entry block whatever the builder's position — the
/// property [`FnBuilder::alloca_in_entry`] holds and this door inherits. An
/// alloca inside a loop body reserves a fresh frame slot per iteration.
#[test]
fn test_slot_in_entry_lands_in_the_entry_block_from_a_later_one() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);

    let later = fb.append_in(f, "later");
    fb.br(later).expect("reach the later block");
    fb.position(later);
    let slot = fb.slot_in_entry(i64t, "late.slot").expect("an entry slot");

    let entry = fb.entry_block(f).expect("the fixture has an entry");
    assert_eq!(
        slot.ptr()
            .instruction()
            .expect("an alloca is an instruction")
            .block()
            .expect("the alloca sits in a block"),
        entry,
        "the slot is emitted in the entry block, not where the builder stood"
    );
    fb.ret(Some(i64t.const_zero().into()))
        .expect("the function returns");
    assert_valid!(module);
}

/// A typed load answers the shape the address already carried, so the caller
/// asks once instead of loading and then downcasting.
#[test]
fn test_a_typed_load_answers_what_the_address_holds() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64t = ctx.types().int(IntBits::B64);

    let slot = Addr::assume(fb.alloca_in_entry(i64t, "slot").expect("a slot"), i64t);
    fb.store_at(slot, i64t.const_bits(7, SignFill::Zeroed))
        .expect("the slot is written");

    let loaded = fb.load_int_at(slot, "v").expect("an integer comes back");
    fb.ret(Some(loaded.into())).expect("the integer returns");

    assert_valid!(module);
}

/// Asked for the wrong shape, the door refuses **against the address** — which
/// is the thing that was wrong. Loading first and downcasting after reports the
/// same mismatch one instruction too late, with the value already emitted.
#[test]
fn test_a_typed_load_refuses_an_address_holding_another_shape() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let ptr_ty = fb.pointer_type();

    let holds_a_pointer = Addr::assume(fb.alloca_in_entry(ptr_ty, "slot").expect("a slot"), ptr_ty);

    assert!(
        fb.load_int_at(holds_a_pointer, "v").is_err(),
        "an address holding a pointer answers no integer"
    );
    assert!(
        fb.load_ptr_at(holds_a_pointer, "v").is_ok(),
        "and answers a pointer, which is what it holds"
    );
}
