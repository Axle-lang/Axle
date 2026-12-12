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

use axle_common::word::ByteOrder;
use axle_common::IntBits;

use crate::ir::Context;
use crate::machine::AbiLayout;
use crate::types::{array_type_of, FloatBits, Packing, Repr};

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

/// The layout of a big-endian target: the `E` mark at the head of the string.
const BIG_ENDIAN_LAYOUT: &str = "E-m:e-i64:64-n32:64-S128";

/// A struct with no fields is the zero-sized case: its size is zero, and its
/// alignment is the smallest a type can have.
#[test]
fn test_abi_size_of_a_zero_field_struct_is_zero_with_alignment_one() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);
    let empty = ctx.types().struct_of(&[], Packing::Padded);

    assert_eq!(layout.abi_size(empty), 0);
    assert_eq!(layout.abi_alignment(empty), 1);
}

/// No field exists to sit at an offset, so every index is out of range and must
/// answer `None`: a fabricated offset would be indexed into a struct with no bytes.
#[test]
fn test_offset_of_element_on_a_zero_field_struct_is_none() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);
    let empty = ctx.types().struct_of(&[], Packing::Padded);

    assert_eq!(layout.offset_of_element(empty, 0), None);
}

/// A zero-length array occupies no bytes but keeps its element's alignment, so an
/// address computed through it still aligns like the element.
#[test]
fn test_abi_size_of_a_zero_length_array_is_zero_and_keeps_the_element_alignment() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);
    let empty = array_type_of(ctx.types().int(IntBits::B64), 0).expect("zero fits LLVM's count");

    assert_eq!(layout.abi_size(empty), 0);
    assert_eq!(layout.abi_alignment(empty), 8);
}

/// A single field is its own size and alignment, and it sits at offset zero.
#[test]
fn test_size_and_alignment_of_a_single_field_struct_are_those_of_the_field() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);
    let st = ctx
        .types()
        .struct_of(&[ctx.types().int(IntBits::B32).into()], Packing::Padded);

    assert_eq!(layout.abi_size(st), 4);
    assert_eq!(layout.abi_alignment(st), 4);
    assert_eq!(layout.offset_of_element(st, 0), Some(0));
}

/// An `i8` followed by an `i32` leaves three bytes of padding: the `i32` sits at
/// offset four and the struct is eight bytes.
#[test]
fn test_offset_of_an_i32_after_an_i8_is_padded_to_four() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);
    let st = ctx.types().struct_of(
        &[
            ctx.types().int(IntBits::B8).into(),
            ctx.types().int(IntBits::B32).into(),
        ],
        Packing::Padded,
    );

    assert_eq!(layout.offset_of_element(st, 1), Some(4));
    assert_eq!(layout.abi_size(st), 8);
    assert_eq!(layout.abi_alignment(st), 4);
}

/// Fields of widths one, two and four bytes sit at offsets zero, two and four: each
/// field starts on a multiple of its own alignment.
#[test]
fn test_offsets_of_mixed_width_fields_each_land_on_their_alignment() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);
    let st = ctx.types().struct_of(
        &[
            ctx.types().int(IntBits::B8).into(),
            ctx.types().int(IntBits::B16).into(),
            ctx.types().int(IntBits::B32).into(),
        ],
        Packing::Padded,
    );

    assert_eq!(layout.offset_of_element(st, 0), Some(0));
    assert_eq!(layout.offset_of_element(st, 1), Some(2));
    assert_eq!(layout.offset_of_element(st, 2), Some(4));
    assert_eq!(layout.abi_size(st), 8);
}

/// The last field starts after the padding that precedes it, and the struct size
/// covers that field's end and rounds up to the struct alignment.
#[test]
fn test_last_field_offset_and_struct_size_cover_the_tail() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);
    let st = ctx.types().struct_of(
        &[
            ctx.types().int(IntBits::B8).into(),
            ctx.types().int(IntBits::B16).into(),
            ctx.types().int(IntBits::B8).into(),
        ],
        Packing::Padded,
    );

    assert_eq!(layout.offset_of_element(st, 2), Some(4));
    assert_eq!(layout.abi_size(st), 6);
    assert_eq!(layout.abi_alignment(st), 2);
}

/// A struct inside a struct keeps its own padding: the inner `{ i64, i8 }` is
/// sixteen bytes aligned to eight, so it starts at offset eight and the outer
/// struct is twenty-four bytes.
#[test]
fn test_nested_aggregate_keeps_its_inner_padding() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);
    let inner = ctx.types().struct_of(
        &[
            ctx.types().int(IntBits::B64).into(),
            ctx.types().int(IntBits::B8).into(),
        ],
        Packing::Padded,
    );
    let outer = ctx.types().struct_of(
        &[ctx.types().int(IntBits::B8).into(), inner.into()],
        Packing::Padded,
    );

    assert_eq!(layout.abi_size(inner), 16);
    assert_eq!(layout.offset_of_element(outer, 1), Some(8));
    assert_eq!(layout.abi_size(outer), 24);
    assert_eq!(layout.abi_alignment(outer), 8);
}

/// An array repeats its element at the element's padded size: two `{ i64, i8 }`
/// elements are two sixteen-byte strides.
#[test]
fn test_array_of_padded_structs_strides_by_the_padded_element_size() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);
    let element = ctx.types().struct_of(
        &[
            ctx.types().int(IntBits::B64).into(),
            ctx.types().int(IntBits::B8).into(),
        ],
        Packing::Padded,
    );
    let pair = array_type_of(element, 2).expect("two elements fit LLVM's count");

    assert_eq!(layout.abi_size(pair), 32);
    assert_eq!(layout.abi_alignment(pair), 8);
}

/// A vector of four `i32` is sixteen bytes aligned to sixteen: the default vector
/// alignment, which the datalayout string used here does not override.
#[test]
fn test_abi_alignment_of_a_four_lane_i32_vector_is_sixteen() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);
    let vector = ctx
        .types()
        .vector(ctx.types().int(IntBits::B32), 4)
        .expect("an integer has a vector form");

    assert_eq!(layout.abi_size(vector), 16);
    assert_eq!(layout.abi_alignment(vector), 16);
}

/// A byte array has alignment one whatever its length, which is how a union body
/// is modelled without raising the alignment of the struct that holds it.
#[test]
fn test_abi_alignment_of_a_byte_array_is_one_whatever_its_length() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);
    let blob = array_type_of(ctx.types().int(IntBits::B8), 8).expect("eight fits LLVM's count");

    assert_eq!(layout.abi_size(blob), 8);
    assert_eq!(layout.abi_alignment(blob), 1);
}

/// Every enumerated struct has a size that is a multiple of its alignment and field
/// offsets that are multiples of each field's alignment: a violation is a misaligned
/// access that LLVM is entitled to assume away.
#[test]
fn test_struct_sizes_and_field_offsets_are_multiples_of_their_alignments() {
    let ctx = Context::new();
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);
    let b8 = Repr::from(ctx.types().int(IntBits::B8));
    let b16 = Repr::from(ctx.types().int(IntBits::B16));
    let b32 = Repr::from(ctx.types().int(IntBits::B32));
    let b64 = Repr::from(ctx.types().int(IntBits::B64));
    let shapes: Vec<Vec<Repr<'_>>> = vec![
        vec![b8, b64],
        vec![b8, b16, b32],
        vec![b64, b8],
        vec![b8, b8, b8],
        vec![b16, b8, b32, b8],
    ];

    for members in &shapes {
        let st = ctx.types().struct_of(members, Packing::Padded);
        let alignment = u64::from(layout.abi_alignment(st));
        assert_eq!(
            layout.abi_size(st) % alignment,
            0,
            "a struct of {members:?} must be sized in whole alignments"
        );
        for (index, member) in members.iter().enumerate() {
            let index = u32::try_from(index).expect("a struct this small has a u32 index");
            let offset = layout
                .offset_of_element(st, index)
                .expect("the index is in range");
            let member_alignment = u64::from(layout.abi_alignment(*member));
            assert_eq!(
                offset % member_alignment,
                0,
                "field {index} of {members:?} must start on a multiple of its alignment"
            );
        }
    }
}

/// The x86-64 layout is little-endian: a load reads an integer back in the order a
/// store wrote it.
#[test]
fn test_byte_order_is_little_for_the_x86_64_layout() {
    let layout = AbiLayout::from_data_layout(X86_64_LAYOUT);

    assert!(matches!(layout.byte_order(), ByteOrder::Little));
}

/// A datalayout with the `E` mark is big-endian, and the oracle reports that rather
/// than inheriting the order of the host it runs on.
#[test]
fn test_byte_order_is_big_for_a_big_endian_layout() {
    let layout = AbiLayout::from_data_layout(BIG_ENDIAN_LAYOUT);

    assert!(matches!(layout.byte_order(), ByteOrder::Big));
}
