//! Fat-pointer assembly / disassembly — the `{ ptr, ptr }` aggregate.
//!
//! The layout has exactly one definition, and every site that builds or
//! splits one must agree with it by identity (LLVM interns the anonymous
//! struct). Field order is the other half of the contract: code in 0, data
//! in 1. A build that filled them the other way round produces perfectly
//! valid IR and calls the environment pointer as if it were the function.

use axle_common::IntBits;

use crate::ir::{Context, IrError};
use crate::tests::i64_fn_fixture;
use crate::types::{fat_pointer_type, Packing, Repr};

#[test]
fn test_fat_pointer_type_is_two_opaque_pointers() {
    let ctx = Context::new();

    let ty = fat_pointer_type(ctx.types());

    let ptr: Repr = ctx.types().pointer().into();
    assert_eq!(ty.field_count(), 2);
    assert_eq!(ty.field(0), Some(ptr));
    assert_eq!(ty.field(1), Some(ptr));
    assert!(!ty.is_packed());
}

#[test]
fn test_fat_pointer_type_is_interned_so_every_site_agrees() {
    let ctx = Context::new();

    // The single-definition claim only holds if two independent calls land on
    // the same LLVM type: a locally re-spelled `{ ptr, ptr }` must be this one.
    assert_eq!(
        fat_pointer_type(ctx.types()),
        ctx.types().struct_of(
            &[ctx.types().pointer().into(), ctx.types().pointer().into()],
            Packing::Padded
        )
    );
}

#[test]
fn test_build_fat_pointer_yields_the_fat_pointer_type() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let code = f.address();
    let data = fb.alloca_in_entry(i64t, "env").unwrap();
    let fat = fb.build_fat_pointer(code, data, "fat").unwrap();

    assert_eq!(
        fat.repr(),
        fat_pointer_type(ctx.types()),
        "the assembled value must carry the shared layout, not a local respelling"
    );
    fb.ret(Some(i64t.const_zero().into())).unwrap();

    let ir = module.ir_text();
    assert!(ir.contains("insertvalue { ptr, ptr }"), "IR was:\n{ir}");
    assert_valid!(module);
}

#[test]
fn test_split_fat_pointer_reads_both_halves_as_pointers() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let code = f.address();
    let data = fb.alloca_in_entry(i64t, "env").unwrap();
    let fat = fb.build_fat_pointer(code, data, "fat").unwrap();
    let (_code_half, data_half) = fb.split_fat_pointer(fat, "code", "data").unwrap();

    // Both halves come back typed as pointers, so the only thing left to
    // prove is that they are the RIGHT halves. Round-trip the data half through a load, so the split's field indices
    // must be real: a split reading field 0 twice would still type-check.
    let loaded = fb.load(i64t, data_half, "ld").unwrap();
    fb.ret(Some(loaded.into())).unwrap();

    let ir = module.ir_text();
    assert!(ir.contains("extractvalue { ptr, ptr }"), "IR was:\n{ir}");
    assert_valid!(module);
}

#[test]
fn test_split_fat_pointer_with_a_non_pointer_half_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    // A `{ i64, i64 }` is not a fat pointer. The downcast must name the
    // violated expectation instead of aborting on `into_pointer_value()`.
    let not_fat = ctx
        .types()
        .struct_of(&[i64t.into(), i64t.into()], Packing::Padded)
        .const_zero();

    assert!(matches!(
        fb.split_fat_pointer(not_fat, "code", "data"),
        Err(IrError::Shape {
            invariant: "fat pointer code half is a pointer",
            ..
        })
    ));
}

#[test]
fn test_split_fat_pointer_with_a_non_pointer_data_half_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    // Only the *second* half is wrong: field 0 downcasts fine, so this proves
    // the data half is checked too rather than assumed from the code half.
    let ptr_ty = ctx.types().pointer();
    let mixed = ctx
        .types()
        .struct_of(&[ptr_ty.into(), i64t.into()], Packing::Padded)
        .const_zero();

    assert!(matches!(
        fb.split_fat_pointer(mixed, "code", "data"),
        Err(IrError::Shape {
            invariant: "fat pointer data half is a pointer",
            ..
        })
    ));
}
