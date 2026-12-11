//! The representation vocabulary, the value vocabulary and the word-access
//! doors, pinned by what each answers.
//!
//! Three families share the file because each is read back through the others:
//! a representation is checked by minting a constant of it and asking the value
//! for its representation, and a word access is checked by the instructions it
//! leaves behind.
//!
//! - **Representations and the type family** — width, packing, field and lane
//!   queries, and every refusal a constructor returns as a value (`None`, or an
//!   `IrError::Shape` carrying the datum).
//! - **Values** — the narrowing matrix, the constants each kind mints, and the
//!   questions a fold asks (`is_const`, the two integer readings, the defining
//!   load or truncation).
//! - **Word accesses** — the span guard's shape per width, the unaligned load
//!   and store, and the swap that appears exactly when the orders differ.
//!
//! IR assertions read instruction text and relative order, never an SSA name.

use std::cell::Cell;

use axle_common::word::{ByteOrder, WordWidth};
use axle_common::{IntBits, IntKind};

use crate::bounds::InBounds;
use crate::calls::{CallArgs, FnParams};
use crate::compare::IntCmp;
use crate::downcast::call_site_basic;
use crate::ir::{
    Builder, Context, Float, FnBuilder, FromValue, Function, Int, IrError, Pointer, Value,
};
use crate::module::Module;
use crate::tests::i64_fn_fixture;
use crate::types::{array_type_of, FloatBits, FloatRepr, Packing, Repr};
use crate::widths::SignFill;
use crate::word::{ByteSwap, WordShape, WordSpan};

/// Lanes of every fixture vector.
const LANES: u32 = 4;

/// Elements of every fixture array.
const ARRAY_LEN: u32 = 3;

/// The lane value a splat fixture repeats.
const SPLAT_VALUE: u64 = 7;

/// A width LLVM cannot build an integer of.
const WIDTH_PAST_LLVM_CEILING: u32 = u32::MAX;

/// A width no target names, built through the one door that accepts it.
const ODD_WIDTH: u32 = 7;

/// A width past the 64 bits a constant door can read back.
const WIDE_WIDTH: u32 = 128;

/// The byte offset a word-access fixture reads or writes at.
const FIRST_BYTE_OFFSET: u64 = 5;

/// The word a store fixture writes.
const STORED_WORD: u64 = 0xAB;

/// The name the byte-swap stand-in is declared under: a plain name, so the
/// test reads the call and not an intrinsic LLVM would recognise.
const SWAP_STUB: &str = "swap_stub";

/// Each word width with the bytes its span covers.
const WORD_WIDTHS: [(WordWidth, u32); 3] = [
    (WordWidth::W16, 2),
    (WordWidth::W32, 4),
    (WordWidth::W64, 8),
];

/// `fn f(ptr, i64, i64)` — a buffer, an index and a length — positioned at its
/// entry block.
fn buffer_fn_fixture(ctx: &Context) -> (Module<'_>, Builder<'_>, Function<'_>) {
    let module = ctx.open_module("t");
    let builder = ctx.open_builder();
    let types = ctx.types();
    let i64t = types.int(IntBits::B64);
    let signature = FnParams::new()
        .and(types.pointer())
        .and(i64t)
        .and(i64t)
        .fn_type_void(types);
    let f = module.declare_function("f", signature, None);
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    (module, builder, f)
}

/// The three parameters of [`buffer_fn_fixture`].
struct BufferParams<'ctx> {
    base: Pointer<'ctx>,
    index: Int<'ctx>,
    len: Int<'ctx>,
}

fn buffer_params(f: Function<'_>) -> BufferParams<'_> {
    BufferParams {
        base: f
            .param(0)
            .and_then(Value::as_pointer)
            .expect("param 0 is the buffer"),
        index: f
            .param(1)
            .and_then(Value::as_int)
            .expect("param 1 is the index"),
        len: f
            .param(2)
            .and_then(Value::as_int)
            .expect("param 2 is the length"),
    }
}

/// `fn f(double)`, positioned at its entry block.
fn double_fn_fixture(ctx: &Context) -> (Module<'_>, Builder<'_>, Function<'_>) {
    let module = ctx.open_module("t");
    let builder = ctx.open_builder();
    let types = ctx.types();
    let signature = FnParams::new()
        .and(types.float(FloatBits::B64))
        .fn_type_void(types);
    let f = module.declare_function("f", signature, None);
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    (module, builder, f)
}

/// A span over a literal byte offset, so the offset reaches the IR as text.
fn constant_span(ctx: &Context) -> WordSpan<'_> {
    WordSpan::assumed(
        ctx.types()
            .int(IntBits::B64)
            .const_bits(FIRST_BYTE_OFFSET, SignFill::Zeroed),
        "the offset is a literal the fixture chose",
    )
}

/// The byte swap a `width` big-endian access earns on a little-endian target,
/// declared as a plain function.
fn big_endian_swap<'ctx>(
    module: &Module<'ctx>,
    fb: &FnBuilder<'ctx, '_>,
    width: WordWidth,
) -> ByteSwap<'ctx> {
    WordShape {
        width,
        order: ByteOrder::Big,
    }
    .swap(ByteOrder::Little, |w| {
        Ok::<_, IrError>(module.declare_function(SWAP_STUB, fb.byte_swap_type(w), None))
    })
    .expect("declaring the stand-in cannot fail")
    .expect("a big-endian access on a little-endian target needs a swap")
}

/// One representation of each kind, ordered int, struct, float, pointer, array,
/// vector — the order [`repr_narrowings`] answers in.
fn one_of_each_repr(ctx: &Context) -> [Repr<'_>; 6] {
    let types = ctx.types();
    let i64t = types.int(IntBits::B64);
    [
        i64t.into(),
        types.struct_of(&[i64t.into()], Packing::Padded).into(),
        types.float(FloatBits::B64).into(),
        types.pointer().into(),
        array_type_of(i64t, u64::from(ARRAY_LEN))
            .expect("a short array")
            .into(),
        types.vector(i64t, LANES).expect("an i64 lane").into(),
    ]
}

/// Which narrowing doors answer for `repr`, in the order of
/// [`one_of_each_repr`].
fn repr_narrowings(repr: Repr<'_>) -> [bool; 6] {
    [
        repr.as_int().is_some(),
        repr.as_struct().is_some(),
        repr.as_float().is_some(),
        repr.as_pointer().is_some(),
        repr.as_array().is_some(),
        repr.as_vector().is_some(),
    ]
}

/// One value of each kind, ordered int, pointer, float, vector, struct, array —
/// the order [`value_narrowings`] answers in.
fn one_of_each_value(ctx: &Context) -> [Value<'_>; 6] {
    let types = ctx.types();
    let i64t = types.int(IntBits::B64);
    [
        i64t.const_zero().into(),
        types.pointer().const_null().into(),
        types.float(FloatBits::B64).const_zero().into(),
        types
            .vector(i64t, LANES)
            .expect("an i64 lane")
            .const_zero()
            .into(),
        types
            .struct_of(&[i64t.into()], Packing::Padded)
            .const_zero()
            .into(),
        array_type_of(i64t, u64::from(ARRAY_LEN))
            .expect("a short array")
            .const_zero()
            .into(),
    ]
}

/// Which narrowing doors answer for `value`, in the order of
/// [`one_of_each_value`].
fn value_narrowings(value: Value<'_>) -> [bool; 6] {
    [
        value.as_int().is_some(),
        value.as_pointer().is_some(),
        value.as_float().is_some(),
        value.as_vector().is_some(),
        value.as_struct().is_some(),
        value.as_array().is_some(),
    ]
}

/// The one-hot answer a kind at `index` must produce.
fn one_hot(index: usize) -> [bool; 6] {
    let mut answer = [false; 6];
    answer[index] = true;
    answer
}

mod minted_constants;
mod representations;
mod type_family;
mod values;
mod word_access;
