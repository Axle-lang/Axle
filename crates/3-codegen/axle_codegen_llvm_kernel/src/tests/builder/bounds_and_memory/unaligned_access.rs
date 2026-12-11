//! Unaligned accesses and what they mark.

use crate::tests::builder::bounds_and_memory::*;

#[test]
fn test_unaligned_access_of_a_wide_integer_reinterprets_bytes_and_of_a_byte_does_not() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let i32t = ctx.types().int(IntBits::B32);
    let i8t = ctx.types().int(IntBits::B8);
    let wide = fb.alloca_in_entry(i32t, "wide").expect("an entry slot");
    let byte = fb.alloca_in_entry(i8t, "byte").expect("an entry slot");
    let word = i32t.const_bits(STORED_WORD, SignFill::Zeroed);

    let loose_store = fb.store_unaligned(wide, word).expect("store builds");
    let plain_store = fb.store(wide, word).expect("store builds");
    let loose_load = fb
        .load_unaligned(i32t, wide, "loose")
        .expect("load builds")
        .instruction()
        .expect("a load is an instruction");
    let plain_load = fb
        .load(i32t, wide, "plain")
        .expect("load builds")
        .instruction()
        .expect("a load is an instruction");
    let byte_store = fb
        .store_unaligned(byte, i8t.const_bits(STORED_WORD, SignFill::Zeroed))
        .expect("store builds");
    let byte_load = fb
        .load_unaligned(i8t, byte, "b")
        .expect("load builds")
        .instruction()
        .expect("a load is an instruction");

    assert!(loose_store.reinterprets_bytes());
    assert!(loose_load.reinterprets_bytes());
    assert!(
        !plain_store.reinterprets_bytes(),
        "a store at the type's own alignment promises nothing it should not"
    );
    assert!(!plain_load.reinterprets_bytes());
    assert!(
        !byte_store.reinterprets_bytes() && !byte_load.reinterprets_bytes(),
        "a byte's natural alignment is already one"
    );
    fb.ret(Some(i64_param(f).into())).expect("ret builds");
    assert_valid!(module);
}

#[test]
fn test_unaligned_load_of_a_float_a_pointer_and_a_vector_reinterprets_bytes() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let float = ctx.types().float(FloatBits::B64);
    let pointer = ctx.types().pointer();
    let lanes = ctx
        .types()
        .vector(ctx.types().int(IntBits::B32), LANE_COUNT)
        .expect("i32 has lanes");
    let float_slot = fb.alloca_in_entry(float, "d").expect("an entry slot");
    let pointer_slot = fb.alloca_in_entry(pointer, "p").expect("an entry slot");
    let lane_slot = fb.alloca_in_entry(lanes, "v").expect("an entry slot");

    let loads = [
        (
            "float",
            fb.load_unaligned(float, float_slot, "df")
                .expect("load builds")
                .instruction(),
        ),
        (
            "pointer",
            fb.load_unaligned(pointer, pointer_slot, "pf")
                .expect("load builds")
                .instruction(),
        ),
        (
            "vector",
            fb.load_unaligned(lanes, lane_slot, "vf")
                .expect("load builds")
                .instruction(),
        ),
    ];

    for (kind, load) in loads {
        let load = load.expect("a load is an instruction");
        assert!(
            load.reinterprets_bytes(),
            "an align-1 {kind} load moves more than a byte it promises nothing about"
        );
    }
}

#[test]
fn test_unaligned_move_of_an_aggregate_is_a_layout_and_not_a_reinterpretation() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let fb = builder.ir();
    let word = ctx.types().int(IntBits::B64);
    let pair = ctx
        .types()
        .struct_of(&[word.into(), word.into()], Packing::Padded);
    let slot = fb.alloca_in_entry(pair, "pair").expect("an entry slot");

    let load = fb
        .load_unaligned(pair, slot, "agg")
        .expect("load builds")
        .instruction()
        .expect("a load is an instruction");
    let store = fb
        .store_unaligned(slot, pair.const_zero())
        .expect("store builds");

    assert!(!load.reinterprets_bytes());
    assert!(!store.reinterprets_bytes());
}
