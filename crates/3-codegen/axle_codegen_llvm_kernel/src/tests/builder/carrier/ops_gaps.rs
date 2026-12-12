//! The `builder/blocks/ops.rs` operations no other suite reaches: the alignment-
//! stating load, the overlap-tolerant move, the aggregate insert/extract
//! pair, the indirect call, and the entry-block call placement.
//!
//! Each is chosen for the same reason: it has a property `module.verify()`
//! cannot see. An unaligned load that kept its natural alignment is valid IR
//! that lies to the optimiser; a `memmove` forwarded to `memcpy` is valid IR
//! that corrupts overlapping ranges; a call placed where the caller stood
//! instead of at the top of the block it names is valid IR that runs inside a
//! loop. So the assertions read the emitted opcode and the instruction's
//! parent block, not the verifier's verdict.

use axle_common::IntBits;

use crate::builder::{self, FloatBits};
use crate::calls::{CallArgs, FnParams};
use crate::ir::{Context, IrError};
use crate::tests::i64_fn_fixture;
use crate::types::{array_type_of, Packing};
use crate::widths::SignFill;

/// `load_unaligned`'s whole reason to exist is the `align 1` it states: a
/// plain load of the same type carries the pointee's natural alignment,
/// which is a *promise* about the address. Both are asserted, so a wrapper
/// that dropped the `set_alignment` — leaving the two loads identical — is
/// caught by the pair rather than by the presence of one.
#[test]
fn test_load_unaligned_states_byte_alignment_where_a_plain_load_states_the_natural_one() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let slot = fb.alloca_in_entry(i64t, "s").expect("alloca builds");
    fb.store(slot, i64t.const_zero()).expect("store builds");
    let natural = fb.load(i64t, slot, "nat").expect("plain load builds");
    let loose = fb
        .load_unaligned(i64t, slot, "loose")
        .expect("unaligned load builds");
    let sum = fb.int_add(natural, loose, "out").expect("add builds");
    fb.ret(Some(sum.into())).expect("ret builds");

    let ir = module.ir_text();
    assert!(
        ir.contains("%loose = load i64, ptr %s, align 1"),
        "the unaligned load must state align 1 — anything else is a promise \
         about the address the caller did not make:\n{ir}"
    );
    // The natural alignment is whatever the module's datalayout says, and this
    // fixture sets none. What must hold on every target is that the two forms
    // are *distinguishable*: a wrapper that dropped the `set_alignment` would
    // make the unaligned load identical to the plain one, and the `align 1`
    // assertion alone would still pass anywhere the natural alignment is 1.
    assert!(
        !ir.contains("%nat = load i64, ptr %s, align 1"),
        "the plain load must not state byte alignment — otherwise the unaligned \
         form states nothing the plain one does not:\n{ir}"
    );
    assert_valid!(module);
}

/// `store_unaligned` is the write half, and the pair is asserted for the same
/// reason: a wrapper that dropped the `set_alignment` would make it the plain
/// `store`, and an `align 1` assertion alone would still pass on a target
/// whose natural alignment happens to be 1.
#[test]
fn test_store_unaligned_states_byte_alignment_where_a_plain_store_states_the_natural_one() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let slot = fb.alloca_in_entry(i64t, "s").expect("alloca builds");
    fb.store(slot, i64t.const_zero())
        .expect("plain store builds");
    fb.store_unaligned(slot, i64t.const_bits(7, SignFill::Zeroed))
        .expect("unaligned store builds");
    fb.ret(Some(i64t.const_zero().into())).expect("ret builds");

    let ir = module.ir_text();
    assert!(
        ir.contains("store i64 7, ptr %s, align 1"),
        "the unaligned store must state align 1 — anything else is a promise about \
         the address the caller did not make:\n{ir}"
    );
    assert!(
        !ir.contains("store i64 0, ptr %s, align 1"),
        "the plain store must not state byte alignment — otherwise the unaligned \
         form states nothing the plain one does not:\n{ir}"
    );
    assert_valid!(module);
}

/// A lane asks for its width in alignment and allocated storage provides 16, so
/// a plain load and store of one claim 16 — the cap both doors apply. The `i8`
/// load is the other half: a cap that raised a claim to 16 would pass the lane
/// assertions and state a promise about an odd address.
#[test]
fn test_lane_load_and_store_claim_no_more_than_the_allocation_alignment() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let lane = ctx
        .types()
        .vector(ctx.types().float(FloatBits::B64), 4)
        .expect("four f64 lanes are a vector type");
    let i8t = ctx.types().int(IntBits::B8);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let slot = fb.alloca_in_entry(lane, "lane").expect("alloca builds");
    let back = fb.load(lane, slot, "back").expect("lane load builds");
    fb.store(slot, back).expect("lane store builds");
    let byte_slot = fb.alloca_in_entry(i8t, "b").expect("alloca builds");
    fb.load(i8t, byte_slot, "byte").expect("byte load builds");
    fb.ret(Some(i64t.const_zero().into())).expect("ret builds");

    let ir = module.ir_text();
    assert!(
        ir.contains("%back = load <4 x double>, ptr %lane, align 16"),
        "a lane load must claim at most the allocation alignment:\n{ir}"
    );
    assert!(
        ir.contains("store <4 x double> %back, ptr %lane, align 16"),
        "a lane store must claim at most the allocation alignment:\n{ir}"
    );
    assert!(
        ir.contains("%byte = load i8, ptr %b, align 1"),
        "the cap narrows a claim and never widens one:\n{ir}"
    );
    assert_valid!(module);
}

/// `memmove` and `memcpy` differ only in whether the ranges may overlap, so
/// the wrong forwarding produces valid IR that corrupts a self-overlapping
/// shift and nothing else. The intrinsic name is the only observable.
#[test]
fn test_memmove_emits_the_overlap_tolerant_intrinsic() {
    let ctx = Context::new();
    let (module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fb = builder.ir();

    let buf = fb
        .alloca_in_entry(array_type_of(i64t, 4).unwrap(), "buf")
        .expect("alloca builds");
    fb.memmove(buf, 8, buf, 8, i64t.const_bits(16, SignFill::Zeroed))
        .expect("memmove builds");
    fb.ret(Some(i64t.const_zero().into())).expect("ret builds");

    let ir = module.ir_text();
    assert!(
        ir.contains("llvm.memmove"),
        "memmove must lower to @llvm.memmove:\n{ir}"
    );
    assert!(
        !ir.contains("llvm.memcpy"),
        "memmove must not lower to @llvm.memcpy — the two differ exactly on \
         overlapping ranges, which is the case memmove exists for:\n{ir}"
    );
    assert_valid!(module);
}

/// The aggregate pair, round-tripped: what goes into field `i` must come back
/// out of field `i`. Reading field 0 after writing field 1 is valid IR that
/// returns the wrong half of a fat pointer.
#[test]
fn test_insert_then_extract_value_returns_the_field_that_was_written() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let i32t = ctx.types().int(IntBits::B32);
    let st = ctx
        .types()
        .struct_of(&[i32t.into(), i64t.into()], Packing::Padded);
    let fb = builder.ir();

    let p = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();
    let filled = fb
        .insert_field(st.const_zero(), p, 1, "ins")
        .expect("insertvalue builds");
    let read_back = fb
        .extract_field(filled, 1, "ext")
        .expect("extractvalue builds");
    assert_eq!(
        read_back.repr(),
        i64t.into(),
        "field 1 is the i64 one: an off-by-one field index reads the i32 \
         instead, which is valid IR and the wrong value"
    );
    // Field 0 is the untouched i32, so its width distinguishes the two slots.
    let other = fb
        .extract_field(filled, 0, "ext0")
        .expect("extractvalue builds");
    assert_eq!(
        other.repr(),
        i32t.into(),
        "field 0 must stay the i32 the struct declares"
    );

    fb.ret(Some(read_back.as_int().unwrap().into()))
        .expect("ret builds");
    assert_valid!(module);
}

/// Index boundaries on a 2-field aggregate: `len - 1` is the last valid slot,
/// `len` and `len + 1` are past the end. inkwell refuses them; the wrapper
/// must surface the refusal rather than panicking or emitting a read of
/// whatever follows the aggregate.
#[test]
fn test_aggregate_index_past_the_last_field_is_refused_on_both_ops() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let st = ctx
        .types()
        .struct_of(&[i64t.into(), i64t.into()], Packing::Padded);
    let fb = builder.ir();

    assert!(
        fb.extract_field(st.const_zero(), 1, "last").is_ok(),
        "field len-1 is the last valid slot"
    );
    for index in [2u32, 3] {
        assert!(
            fb.extract_field(st.const_zero(), index, "oob").is_err(),
            "extract_value at field {index} of a 2-field struct must be refused"
        );
        assert!(
            fb.insert_field(st.const_zero(), i64t.const_zero(), index, "oob")
                .is_err(),
            "insert_value at field {index} of a 2-field struct must be refused"
        );
    }
}

/// `struct_gep`'s index domain on a wider struct: every declared field is
/// reachable and the first one past the end is a `Shape` refusal. A 3-field
/// struct rather than a 1-field one, so an implementation that only ever
/// checked "index == 0" cannot pass.
#[test]
fn test_struct_gep_covers_every_field_and_stops_at_the_arity() {
    let ctx = Context::new();
    let (_module, builder, _f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let i8t = ctx.types().int(IntBits::B8);
    let st = ctx
        .types()
        .struct_of(&[i8t.into(), i64t.into(), i8t.into()], Packing::Padded);
    let fb = builder.ir();

    let ptr = fb.alloca_in_entry(st, "s").expect("alloca builds");
    for index in 0..3u32 {
        assert!(
            fb.struct_gep(st, ptr, index, "f").is_ok(),
            "field {index} is declared and must be reachable"
        );
    }
    assert!(
        matches!(
            fb.struct_gep(st, ptr, 3, "past"),
            Err(IrError::IllegalArgument {
                what: "struct_gep: the struct declares no field at that index",
                ..
            })
        ),
        "field 3 of a 3-field struct must be refused, and named as an index \
         problem rather than as a pointee problem"
    );
}

/// An indirect call has no `FunctionValue` to read a signature off, so the
/// caller supplies the `FunctionType` — and a wrapper that ignored it, or
/// passed the wrong one, produces a call whose argument marshalling does not
/// match the callee.
#[test]
fn test_call_indirect_through_a_function_pointer_builds_valid_ir() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let i64t = ctx.types().int(IntBits::B64);
    let fn_ty = FnParams::new().and(i64t).fn_type(i64t);
    let callee = module.declare_function("g", fn_ty, None);
    let fb = builder.ir();

    let p = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();
    let as_ptr = callee.address();
    let site = fb
        .call_indirect(fn_ty, as_ptr, &CallArgs::new().and(p), "ind")
        .expect("indirect call builds");
    let returned =
        builder::call_site_basic(site).expect("an i64-returning callee yields a basic value");
    fb.ret(Some(returned.as_int().unwrap().into()))
        .expect("ret builds");

    let ir = module.ir_text();
    assert!(
        ir.contains("call i64 @g(i64 %0)") || ir.contains("call i64 %"),
        "the indirect call must carry the caller-supplied signature:\n{ir}"
    );
    assert_valid!(module);
}

/// The placement contract of `call_at_top_of`, which is the twin of
/// `alloca_in_entry`'s: the call must land at the **top of the named block**
/// and the caller must stay where it stood. Placement is invisible to
/// `verify()` — a call emitted where the caller stands is perfectly valid IR
/// that runs once per loop iteration instead of once per function.
#[test]
fn test_call_at_top_of_places_the_call_first_and_leaves_the_caller_positioned() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let callee = module.declare_function("g", FnParams::new().fn_type_void(ctx.types()), None);
    let fb = builder.ir();

    // Entry already carries an instruction, so the placement takes the
    // "before the first instruction" arm rather than the empty-block one.
    let p = f
        .param(0)
        .expect("the fixture takes one i64")
        .as_int()
        .unwrap();
    let sum = fb.int_add(p, p, "sum").expect("add builds");
    let body = fb.append("body").expect("append builds");
    fb.br(body).expect("br builds");
    fb.position(body);

    let entry = fb
        .insert_block()
        .expect("the fixture positions in the entry block");
    let site = fb
        .call_at_top_of(entry, callee, &CallArgs::new(), "")
        .expect("hoisted call builds");

    let placed = site.instruction().expect("a call is an instruction");
    assert_eq!(
        entry.first_instruction(),
        Some(placed),
        "the call must be the entry block's first instruction: one emitted \
         where the caller stood would run once per iteration"
    );
    assert_eq!(
        fb.insert_block(),
        Some(body),
        "the caller's insertion point must be untouched by the excursion"
    );

    fb.ret(Some(sum.into())).expect("ret builds");
    assert_valid!(module);
}

/// The empty-block arm of the same placement: a block with no instructions
/// has no "first instruction" to insert before, so the excursion falls
/// through to positioning at the end. Both arms must place the call *inside
/// the named block*, which is the only property the two share.
#[test]
fn test_call_at_top_of_an_empty_block_still_lands_in_that_block() {
    let ctx = Context::new();
    let (module, builder, f) = i64_fn_fixture(&ctx);
    let callee = module.declare_function("g", FnParams::new().fn_type_void(ctx.types()), None);
    let fb = builder.ir();

    let empty = fb.append("empty").expect("append builds");
    let site = fb
        .call_at_top_of(empty, callee, &CallArgs::new(), "")
        .expect("hoisted call builds");
    let placed = site.instruction().expect("a call is an instruction");
    assert_eq!(
        placed.block(),
        Some(empty),
        "the call must land in the named block even when it was empty"
    );

    // Terminate both blocks so the module is valid rather than merely built.
    fb.br(empty).expect("br builds");
    fb.position(empty);
    fb.ret(Some(ctx.types().int(IntBits::B64).const_zero().into()))
        .expect("ret builds");
    let _keeps_f_alive = f;
    assert_valid!(module);
}
