//! Fat-pointer assembly / disassembly — the `{ ptr, ptr }` aggregate.
//!
//! The layout has exactly one definition, and every site that builds or
//! splits one must agree with it by identity (LLVM interns the anonymous
//! struct). Field order is the other half of the contract: code in 0, data
//! in 1. A build that filled them the other way round produces perfectly
//! valid IR and calls the environment pointer as if it were the function.

use inkwell::context::Context;
use inkwell::types::BasicTypeEnum;
use inkwell::AddressSpace;

use super::i64_fn_fixture;
use crate::ir::{FnBuilder, IrError};
use crate::types::fat_pointer_type;

#[test]
fn test_fat_pointer_type_is_two_opaque_pointers() {
    let ctx = Context::create();

    let ty = fat_pointer_type(&ctx);

    let ptr: BasicTypeEnum = ctx.ptr_type(AddressSpace::default()).into();
    assert_eq!(ty.count_fields(), 2);
    assert_eq!(ty.get_field_type_at_index(0), Some(ptr));
    assert_eq!(ty.get_field_type_at_index(1), Some(ptr));
    assert!(!ty.is_packed());
}

#[test]
fn test_fat_pointer_type_is_interned_so_every_site_agrees() {
    let ctx = Context::create();

    // The single-definition claim only holds if two independent calls land on
    // the same LLVM type: a locally re-spelled `{ ptr, ptr }` must be this one.
    assert_eq!(
        fat_pointer_type(&ctx),
        ctx.struct_type(
            &[
                ctx.ptr_type(AddressSpace::default()).into(),
                ctx.ptr_type(AddressSpace::default()).into()
            ],
            false
        )
    );
}

#[test]
fn test_build_fat_pointer_yields_the_fat_pointer_type() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let code = f.as_global_value().as_pointer_value();
    let data = fb.alloca_in_entry(i64t, "env").unwrap();
    let fat = fb.build_fat_pointer(code, data, "fat").unwrap();

    assert_eq!(
        fat.get_type(),
        fat_pointer_type(&ctx),
        "the assembled value must carry the shared layout, not a local respelling"
    );
    fb.ret(Some(&i64t.const_zero())).unwrap();

    let ir = module.print_to_string().to_string();
    assert!(ir.contains("insertvalue { ptr, ptr }"), "IR was:\n{ir}");
    assert_valid!(module);
}

#[test]
fn test_split_fat_pointer_reads_both_halves_as_pointers() {
    let ctx = Context::create();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    let code = f.as_global_value().as_pointer_value();
    let data = fb.alloca_in_entry(i64t, "env").unwrap();
    let fat = fb.build_fat_pointer(code, data, "fat").unwrap();
    let (code_half, data_half) = fb.split_fat_pointer(fat, "code", "data").unwrap();

    let want = ctx.ptr_type(AddressSpace::default());
    assert_eq!(code_half.get_type(), want);
    assert_eq!(data_half.get_type(), want);

    // Round-trip the data half through a load, so the split's field indices
    // must be real: a split reading field 0 twice would still type-check.
    let loaded = fb.load(i64t, data_half, "ld").unwrap().into_int_value();
    fb.ret(Some(&loaded)).unwrap();

    let ir = module.print_to_string().to_string();
    assert!(ir.contains("extractvalue { ptr, ptr }"), "IR was:\n{ir}");
    assert_valid!(module);
}

#[test]
fn test_split_fat_pointer_with_a_non_pointer_half_is_a_shape_error() {
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    // A `{ i64, i64 }` is not a fat pointer. The downcast must name the
    // violated expectation instead of aborting on `into_pointer_value()`.
    let not_fat = ctx
        .struct_type(&[i64t.into(), i64t.into()], false)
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
    let ctx = Context::create();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.i64_type();
    let fb = FnBuilder::new(&ctx, &builder);

    // Only the *second* half is wrong: field 0 downcasts fine, so this proves
    // the data half is checked too rather than assumed from the code half.
    let ptr_ty = ctx.ptr_type(AddressSpace::default());
    let mixed = ctx
        .struct_type(&[ptr_ty.into(), i64t.into()], false)
        .const_zero();

    assert!(matches!(
        fb.split_fat_pointer(mixed, "code", "data"),
        Err(IrError::Shape {
            invariant: "fat pointer data half is a pointer",
            ..
        })
    ));
}
