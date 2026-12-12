//! Call-site conventions and return/parameter facts, attached and read back out of the printed IR.

use crate::annotate::attributes::tests::*;

#[test]
fn test_set_call_conv_sets_fastcc() {
    // LLVM `fastcc` numeric id is 8.
    const FASTCC: u32 = 8;
    let context = Context::new();
    let module = context.open_module("t");
    let f = two_ptr_fn(&context, &module, "f");
    set_call_conv(f, FASTCC);
    assert_eq!(f.call_convention(), FASTCC);
    let ir = module.ir_text();
    assert!(ir.contains("fastcc"), "fastcc must appear; got:\n{ir}");
}

/// A call-site parameter attribute (`align`) attaches on the call operand,
/// not the callee declaration — the shape the inline memcpy / memset
/// lowerings rely on. `set_call_site_conv` likewise round-trips.
#[test]
fn test_call_site_param_align_and_conv_round_trip() {
    const FASTCC: u32 = 8;
    let context = Context::new();
    let module = context.open_module("t");
    let ptr = context.types().pointer();

    let callee = module.declare_function(
        "g",
        FnParams::new().and(ptr).fn_type_void(context.types()),
        None,
    );
    let caller = module.declare_function(
        "f",
        FnParams::new().and(ptr).fn_type_void(context.types()),
        None,
    );
    let builder = context.open_builder();
    let ir = builder.ir();
    ir.position(ir.append_in(caller, "entry"));
    let arg = caller
        .param(0)
        .and_then(Value::as_pointer)
        .expect("caller has one pointer param");
    let site = ir
        .call(callee, &CallArgs::new().and(arg), "c")
        .expect("build call");
    apply_call_param_align(
        context.types(),
        site,
        ProvenAlignment::claim(16).expect("16 is representable"),
        0,
    );
    set_call_site_conv(site, FASTCC);
    ir.ret(None).expect("ret void");
    assert_eq!(site.call_convention(), FASTCC, "call conv round-trips");
    let ir = module.ir_text();
    assert!(
        ir.contains("align 16"),
        "call-site align 16 must attach on the operand; got:\n{ir}"
    );
}

/// The two call-site **return** doors. `dereferenceable_or_null(n)` lands on
/// the return slot with its exact count; the alignment door takes a
/// [`ProvenAlignment`], so `align 0` / `align 12` — operands LLVM has no
/// encoding for — are not values it can be handed. The frontier is the type,
/// not a runtime check.
#[test]
fn test_call_site_return_doors_state_their_operands_and_cannot_carry_a_bad_align() {
    let context = Context::new();
    let module = context.open_module("call_return");
    let ptr = context.types().pointer();
    let callee = module.declare_function("alloc", FnParams::new().fn_type(ptr), None);
    let caller = module.declare_function("f", FnParams::new().fn_type(ptr), None);
    let builder = context.open_builder();
    let ir = builder.ir();
    ir.position(ir.append_in(caller, "entry"));

    let site = ir.call(callee, &CallArgs::new(), "c").expect("build call");
    apply_call_return_align(
        context.types().context(),
        site,
        ProvenAlignment::claim(8).expect("8 is representable"),
    );
    apply_call_return_dereferenceable_or_null(context.types().context(), site, 16);
    let returned = call_site_basic(site).expect("alloc returns a pointer as a basic value");
    ir.ret(Some(returned)).expect("ret builds");

    let text = module.ir_text();
    assert!(
        text.contains("align 8"),
        "the return alignment must reach the call site; got:\n{text}"
    );
    assert!(
        text.contains("dereferenceable_or_null(16)"),
        "the return byte count must reach the call site; got:\n{text}"
    );
    module.verify().expect("module must verify");
}
