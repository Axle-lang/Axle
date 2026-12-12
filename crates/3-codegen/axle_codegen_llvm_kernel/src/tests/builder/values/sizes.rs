//! [`FnBuilder::type_size_i64`] / [`FnBuilder::type_align_i64`] — the ABI
//! measures, normalised to the width every runtime allocator signature
//! expects.
//!
//! LLVM renders both measures as target-independent constant *expressions*
//! (a `getelementptr` on a null pointer, read back as an integer), resolved
//! to a number only once a datalayout is in force. A test therefore cannot
//! assert "4"; what it can assert — and what the drift this module closes
//! actually is — is that the operand comes out `i64`, that a size is not an
//! alignment, and that an unsized type is refused instead of silently
//! producing nothing.

use axle_common::IntBits;

use crate::calls::{CallArgs, FnParams};
use crate::ir::{Context, IrError};
use crate::types::{FloatBits, Packing};

/// The measure is `i64` whatever the target's index width, because that is
/// the width the allocator signatures declare.
#[test]
fn test_type_size_i64_yields_an_i64_operand() {
    let ctx = Context::new();
    let (_module, builder, _f) = crate::tests::i64_fn_fixture(&ctx);
    let fb = builder.ir();

    let size = fb
        .type_size_i64(ctx.types().int(IntBits::B32), "size")
        .expect("a sized type has a size");
    assert_eq!(
        size.bits(),
        64,
        "an allocator argument must be i64 on every target"
    );
}

/// A size is not an alignment, and the size of one type is not the size of
/// another. Both hold as *distinct constant expressions* even where the
/// numbers coincide, so this catches the two ways a normalising helper can
/// be wired to the wrong LLVM query.
#[test]
fn test_type_size_i64_and_type_align_i64_are_distinct_measures() {
    let ctx = Context::new();
    let (_module, builder, _f) = crate::tests::i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i32_ty = ctx.types().int(IntBits::B32);

    let size_i32 = fb.type_size_i64(i32_ty, "s32").expect("sized");
    let size_i64 = fb
        .type_size_i64(ctx.types().int(IntBits::B64), "s64")
        .expect("sized");
    let align_i32 = fb.type_align_i64(i32_ty, "a32").expect("aligned");

    assert_ne!(
        size_i32, size_i64,
        "two types must not share one size operand"
    );
    assert_ne!(
        size_i32, align_i32,
        "the size query must not be wired to the alignment query"
    );
    assert_eq!(
        align_i32.bits(),
        64,
        "an alignment operand is normalised like a size"
    );
}

/// A struct type built from fields measures the aggregate, and the operand
/// is usable where an `i64` is declared — the end-to-end property the whole
/// normalisation exists for: pass it to a `void(i64)` callee and the module
/// still verifies.
#[test]
fn test_type_size_i64_passes_as_an_i64_call_argument() {
    let ctx = Context::new();
    let (module, builder, _f) = crate::tests::i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i64_ty = ctx.types().int(IntBits::B64);
    let st = ctx.types().struct_of(
        &[
            ctx.types().int(IntBits::B32).into(),
            ctx.types().float(FloatBits::B64).into(),
        ],
        Packing::Padded,
    );

    let size = fb.type_size_i64(st, "size").expect("a sized struct");
    let callee = module.declare_function(
        "take_size",
        FnParams::new().and(i64_ty).fn_type_void(ctx.types()),
        None,
    );
    fb.call(callee, &CallArgs::new().and(size), "")
        .expect("call");
    fb.ret(Some(i64_ty.const_zero().into())).expect("ret");
    assert_valid!(module);
}

/// Degenerate type: an opaque struct is declared but never defined, so it
/// has no size. The refusal is typed here rather than surfacing as a
/// missing argument far downstream.
#[test]
fn test_type_size_i64_of_an_opaque_struct_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = crate::tests::i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let opaque = ctx.types().named_struct("never.defined");
    assert!(!opaque.is_sized(), "test setup: the struct must be opaque");

    match fb.type_size_i64(opaque, "size") {
        Err(IrError::Shape { invariant: msg, .. }) => assert!(
            msg.contains("statically known size"),
            "the refusal must name the missing size; got: {msg}"
        ),
        other => panic!("an opaque struct has no size, expected a Shape refusal, got {other:?}"),
    }
}
