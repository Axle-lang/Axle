//! [`AbiLayout`] — the datalayout-driven size / alignment oracle.
//!
//! Every number this hands back becomes an `align N` /
//! `dereferenceable(N)` / allocation size in the emitted IR, i.e. a
//! promise to LLVM. An over-stated alignment or an under-stated size is
//! not a wrong answer the verifier catches — it is a promise LLVM acts on,
//! and the result is a misaligned vector load or a read past the end.
//!
//! The datalayout is spelled out rather than scraped from the host, so
//! the expected numbers are fixed constants and the test asserts the real
//! contract instead of restating whatever the oracle happens to return.

use axle_common::IntBits;

use crate::ir::Context;
use crate::machine::AbiLayout;
use crate::types::{array_type_of, FloatBits, Packing};

/// The x86_64 SysV datalayout, pinned so the expected sizes / offsets below
/// are ground truth rather than host-dependent.
const X86_64_LAYOUT: &str =
    "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-f80:128-n8:16:32:64-S128";

#[test]
fn test_abi_size_of_scalars_matches_the_datalayout() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);

    assert_eq!(layout.abi_size(ctx.types().int(IntBits::B8)), 1);
    assert_eq!(layout.abi_size(ctx.types().int(IntBits::B32)), 4);
    assert_eq!(layout.abi_size(ctx.types().int(IntBits::B64)), 8);
    assert_eq!(layout.abi_size(ctx.types().float(FloatBits::B64)), 8);
}

#[test]
fn test_abi_alignment_of_scalars_matches_the_datalayout() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);

    assert_eq!(layout.abi_alignment(ctx.types().int(IntBits::B8)), 1);
    assert_eq!(layout.abi_alignment(ctx.types().int(IntBits::B32)), 4);
    // `i64:64` in the string above: an oracle ignoring the datalayout and
    // guessing would land on 4 here on a 32-bit-ish default.
    assert_eq!(layout.abi_alignment(ctx.types().int(IntBits::B64)), 8);
}

#[test]
fn test_abi_size_of_a_padded_struct_counts_the_tail_padding() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);
    // { i64, i8 } → 8 + 1 + 7 tail padding.
    let st = ctx.types().struct_of(
        &[
            ctx.types().int(IntBits::B64).into(),
            ctx.types().int(IntBits::B8).into(),
        ],
        Packing::Padded,
    );

    assert_eq!(
        layout.abi_size(st),
        16,
        "the ABI-padded size is what an allocation reserves: reporting the 9 \
         unpadded bytes would under-state every `dereferenceable` built on it"
    );
    assert_eq!(layout.abi_alignment(st), 8);
}

#[test]
fn test_abi_size_of_a_packed_struct_drops_the_padding() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);
    let packed = ctx.types().struct_of(
        &[
            ctx.types().int(IntBits::B64).into(),
            ctx.types().int(IntBits::B8).into(),
        ],
        Packing::Packed,
    );

    // The packed differential: same fields, no padding. An oracle that ignored
    // the packed flag would over-state this by 7 bytes.
    assert_eq!(layout.abi_size(packed), 9);
    assert_eq!(layout.abi_alignment(packed), 1);
}

#[test]
fn test_offset_of_element_walks_past_the_padding() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);
    // { i8, i64 }: field 1 sits at 8, not at 1 — the padding is the point.
    let st = ctx.types().struct_of(
        &[
            ctx.types().int(IntBits::B8).into(),
            ctx.types().int(IntBits::B64).into(),
        ],
        Packing::Padded,
    );

    assert_eq!(layout.offset_of_element(st, 0), Some(0));
    assert_eq!(
        layout.offset_of_element(st, 1),
        Some(8),
        "an offset that ignored alignment padding would address the middle of \
         field 1 and corrupt every read through it"
    );
}

#[test]
fn test_offset_of_element_past_the_last_field_is_none() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);
    let st = ctx.types().struct_of(
        &[
            ctx.types().int(IntBits::B8).into(),
            ctx.types().int(IntBits::B64).into(),
        ],
        Packing::Padded,
    );

    // Out of range must be `None`, not a fabricated offset a caller would then
    // GEP with.
    assert_eq!(layout.offset_of_element(st, 2), None);
    assert_eq!(layout.offset_of_element(st, 99), None);
}

#[test]
fn test_offset_of_element_on_a_packed_struct_has_no_padding() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);
    let packed = ctx.types().struct_of(
        &[
            ctx.types().int(IntBits::B8).into(),
            ctx.types().int(IntBits::B64).into(),
        ],
        Packing::Packed,
    );

    assert_eq!(layout.offset_of_element(packed, 1), Some(1));
}

#[test]
fn test_abi_size_of_an_array_is_the_padded_element_size_times_the_count() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);

    assert_eq!(
        layout.abi_size(
            array_type_of(ctx.types().int(IntBits::B64), 4).expect("the count fits LLVM")
        ),
        32
    );
    assert_eq!(
        layout
            .abi_size(array_type_of(ctx.types().int(IntBits::B8), 3).expect("the count fits LLVM")),
        3
    );
    assert_eq!(
        layout.abi_alignment(
            array_type_of(ctx.types().int(IntBits::B64), 4).expect("the count fits LLVM")
        ),
        8
    );
}

#[test]
fn test_abi_alignment_of_a_pointer_matches_the_datalayout() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);
    let ptr = ctx.types().pointer();

    assert_eq!(layout.abi_size(ptr), 8);
    assert_eq!(layout.abi_alignment(ptr), 8);
}
