//! Parameter- and return-position attributes, attached and read back out of the printed IR.

use crate::annotate::attributes::tests::*;

#[test]
fn test_apply_param_attr_lands_at_requested_index() {
    let context = Context::new();
    let module = context.open_module("t");
    let f = two_ptr_fn(&context, &module, "f");
    // A body makes `f` a definition, so its params print as `%0` / `%1`
    // (a bare declaration prints `declare void @f(ptr, ptr nonnull)` with no
    // value names, and the index assertion could not observe placement).
    let builder = context.open_builder();
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    ir.ret(None).expect("ret void");
    // Stamp nonnull on the SECOND parameter only.
    apply_param_attr(context.types(), f, AttrKind::Nonnull, 1);
    let ir = module.ir_text();
    assert!(
        ir.contains("nonnull %1"),
        "nonnull must land on param 1; got:\n{ir}"
    );
    assert!(
        !ir.contains("nonnull %0"),
        "param 0 must carry no nonnull; got:\n{ir}"
    );
    module.verify().expect("module must verify");
}

#[test]
fn test_apply_return_attr_appears_on_return_slot() {
    let context = Context::new();
    let module = context.open_module("t");
    let ptr = context.types().pointer();
    let f = module.declare_function("g", FnParams::new().fn_type(ptr), None);
    apply_return_attr(context.types(), f, AttrKind::Noalias);
    let ir = module.ir_text();
    assert!(
        ir.contains("noalias"),
        "return noalias must attach; got:\n{ir}"
    );
    module.verify().expect("module must verify");
}

/// EVERY parameter-position [`AttrKind`] resolves and round-trips on a
/// pointer parameter — including `CapturesNone`, whose LLVM 21 spelling is
/// `captures(none)` (the retired standalone `nocapture`). Each on its own
/// function so `readonly` + `writeonly` never collide on one param.
#[test]
fn test_every_param_position_attr_kind_round_trips_in_ir() {
    let cases = [
        (AttrKind::Nonnull, "nonnull"),
        (AttrKind::Noundef, "noundef"),
        (AttrKind::Noalias, "noalias"),
        (AttrKind::ReadonlyParam, "readonly"),
        (AttrKind::WriteonlyParam, "writeonly"),
        (AttrKind::CapturesNone, "captures(none)"),
    ];
    let context = Context::new();
    let module = context.open_module("t");
    for (i, (kind, spelling)) in cases.iter().enumerate() {
        let f = defined_one_ptr_fn(&context, &module, &format!("param_attr_{i}"));
        apply_param_attr(context.types(), f, *kind, 0);
        let ir = f.text();
        assert!(
            ir.contains(spelling),
            "{spelling} must resolve and attach on the param; got:\n{ir}"
        );
    }
}

/// `dereferenceable(n)` attaches on the requested parameter with its exact
/// byte count.
#[test]
fn test_apply_param_dereferenceable_prints_exact_byte_count() {
    let context = Context::new();
    let module = context.open_module("t");
    let f = defined_one_ptr_fn(&context, &module, "d");
    apply_param_dereferenceable(context.types(), f, 16, 0);
    let ir = module.ir_text();
    assert!(
        ir.contains("dereferenceable(16)"),
        "dereferenceable(16) must attach; got:\n{ir}"
    );
}

/// `align(n)` attaches on the requested parameter, stating exactly the claim
/// the [`ProvenAlignment`] was narrowed to.
#[test]
fn test_apply_param_align_prints_exact_alignment() {
    let context = Context::new();
    let module = context.open_module("t");
    let f = defined_one_ptr_fn(&context, &module, "al");
    apply_param_align(
        context.types(),
        f,
        ProvenAlignment::claim(16).expect("16 is representable"),
        0,
    );
    let ir = module.ir_text();
    assert!(
        ir.contains("align 16"),
        "align 16 must attach on the param; got:\n{ir}"
    );
}

/// A proof past the allocator ceiling is stated at the ceiling: the door prints
/// the claim the type narrowed to, adding nothing of its own. The refusal of a
/// malformed operand — `0`, an odd alignment — lives at the claim, which no
/// value reaching this door can bypass.
#[test]
fn test_apply_param_align_states_the_capped_claim() {
    let context = Context::new();
    let module = context.open_module("t");
    let f = defined_one_ptr_fn(&context, &module, "alcap");
    apply_param_align(
        context.types(),
        f,
        ProvenAlignment::claim(32).expect("32 is representable"),
        0,
    );
    let ir = module.ir_text();
    assert!(
        ir.contains("align 16"),
        "a proof of 32 must state the ceiling, 16; got:\n{ir}"
    );
}

/// The return-position enum attributes (`nonnull`, `noundef`) attach on the
/// return slot of a pointer-returning function.
#[test]
fn test_apply_return_attr_nonnull_and_noundef_attach() {
    let context = Context::new();
    let module = context.open_module("t");
    let ptr = context.types().pointer();
    let f = module.declare_function("r", FnParams::new().fn_type(ptr), None);
    apply_return_attr(context.types(), f, AttrKind::Nonnull);
    apply_return_attr(context.types(), f, AttrKind::Noundef);
    let ir = module.ir_text();
    assert!(ir.contains("nonnull"), "return nonnull; got:\n{ir}");
    assert!(ir.contains("noundef"), "return noundef; got:\n{ir}");
}
