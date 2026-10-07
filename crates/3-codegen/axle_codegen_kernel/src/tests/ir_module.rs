//! [`Module`] — the translation unit, and the one door in it that is `unsafe`.
//!
//! Pins the claims a reader cannot check by looking: erasing a symbol is
//! refused while anything names it (the `unsafe` block's precondition), a
//! linkage round-trips through LLVM, and a module flag stamped twice is
//! stamped once — LLVM refuses to verify a module carrying one name twice.

use axle_common::IntBits;

use crate::calls::{CallArgs, FnParams};
use crate::ir::{Builder, Context, Function};
use crate::module::Linkage;
use crate::types::FnRepr;
use crate::widths::SignFill;

/// A `fn() -> void` signature, what every declaration here takes.
fn void_fn<'ctx>(ctx: &'ctx Context) -> FnRepr<'ctx> {
    FnParams::new().fn_type_void(ctx.types())
}

/// Emit a body for `f` that branches nowhere: one block, one `ret`.
fn give_body(builder: &Builder<'_>, f: Function<'_>) {
    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    ir.ret(None).expect("ret");
}

/// The `unsafe` door's precondition: a call is a use, so a function a call
/// names must survive, or the call's operand would dangle.
#[test]
fn test_erase_if_unused_keeps_a_function_a_call_still_names() {
    let ctx = Context::new();
    let module = ctx.open_module("erase_used");
    let builder = ctx.open_builder();
    let callee = module.declare_function("callee", void_fn(&ctx), None);
    let caller = module.declare_function("caller", void_fn(&ctx), None);

    let ir = builder.ir();
    ir.position(ir.append_in(caller, "entry"));
    ir.call(callee, &CallArgs::new(), "").expect("a call");
    ir.ret(None).expect("ret");

    assert!(!callee.is_unused(), "the call is a use of the callee");
    assert!(
        !callee.erase_if_unused(),
        "a function something refers to must not be erased"
    );
    assert!(
        module.function("callee").is_some(),
        "the refused erase must have left the symbol in place"
    );
    assert!(
        module.verify().is_ok(),
        "the module must still be valid IR:\n{}",
        module.ir_text()
    );
}

/// The other half of the same door: a symbol nothing names *is* erased, and
/// its name is gone from the module afterwards.
#[test]
fn test_erase_if_unused_removes_a_function_nothing_names() {
    let ctx = Context::new();
    let module = ctx.open_module("erase_dead");
    let builder = ctx.open_builder();
    let dead = module.declare_function("dead", void_fn(&ctx), Some(Linkage::Internal));
    give_body(&builder, dead);

    assert!(dead.is_unused(), "nothing in the module names it");
    assert!(dead.erase_if_unused(), "an unused symbol must be erased");
    assert!(
        module.function("dead").is_none(),
        "the erased symbol must no longer resolve"
    );
    assert!(
        module.verify().is_ok(),
        "erasing an unreferenced function leaves valid IR:\n{}",
        module.ir_text()
    );
}

/// Asking for a linkage and reading it back are inverses — the five this back
/// end stamps, and no sixth. `Other` exists only as a read-back answer, so a
/// linkage a caller can name must never arrive as one.
#[test]
fn test_linkage_round_trips_through_llvm_for_every_linkage_a_caller_can_ask_for() {
    let ctx = Context::new();
    let module = ctx.open_module("linkage");

    let asked = [
        Linkage::External,
        Linkage::Internal,
        Linkage::Private,
        Linkage::AvailableExternally,
        Linkage::LinkOnceOdr,
    ];
    for (index, linkage) in asked.iter().enumerate() {
        let name = format!("sym{index}");
        let f = module.declare_function(&name, void_fn(&ctx), Some(*linkage));
        assert_eq!(
            f.linkage(),
            *linkage,
            "{linkage:?} must survive the round trip through LLVM"
        );
        assert_ne!(
            f.linkage(),
            Linkage::Other,
            "a linkage this back end stamps must not read back as Other"
        );

        let g = module.declare_global(&format!("g{index}"), ctx.types().int(IntBits::B32));
        g.set_linkage(*linkage);
        assert_eq!(g.linkage(), *linkage, "a global's linkage round-trips too");
    }
}

/// A second stamp of one flag name changes nothing. LLVM refuses a module
/// carrying the name twice, so this is a `verify()` — and the value the flag
/// holds is still the first one written.
#[test]
fn test_set_flag_once_applies_only_the_first_write_of_a_name() {
    let ctx = Context::new();
    let module = ctx.open_module("flags");
    let first = ctx
        .types()
        .int(IntBits::B32)
        .const_bits(1, SignFill::Zeroed);
    let second = ctx
        .types()
        .int(IntBits::B32)
        .const_bits(4242, SignFill::Zeroed);

    module.set_flag_once("axle.probe", first);
    module.set_flag_once("axle.probe", second);

    assert!(module.has_flag("axle.probe"), "the first write is recorded");
    assert!(
        module.verify().is_ok(),
        "one flag name must be recorded once:\n{}",
        module.ir_text()
    );
    assert!(
        !module.ir_text().contains("4242"),
        "the second write must have been skipped, not applied:\n{}",
        module.ir_text()
    );
}

/// `verify()` is the check the doc says catches invalid-but-linkable shapes.
/// A block left without a terminator is the canonical one, and no later stage
/// reports it against the site that built it — so the gate has to have teeth.
#[test]
fn test_verify_reports_a_block_left_without_a_terminator() {
    let ctx = Context::new();
    let module = ctx.open_module("broken");
    let builder = ctx.open_builder();
    let f = module.declare_function("f", void_fn(&ctx), None);

    let ir = builder.ir();
    ir.position(ir.append_in(f, "entry"));
    ir.ret(None).expect("ret");
    let _unterminated = ir.append_in(f, "dead");

    assert!(
        module.verify().is_err(),
        "a block with no terminator must be refused:\n{}",
        module.ir_text()
    );
}

/// Emptiness is the two lists together: a module with a global and no
/// function is not empty, which is the reading a declaration-only unit would
/// otherwise get wrong.
#[test]
fn test_is_empty_holds_only_until_a_function_or_a_global_lands() {
    let ctx = Context::new();
    let module = ctx.open_module("emptiness");
    assert!(module.is_empty(), "a fresh module holds nothing");

    module.declare_function("f", void_fn(&ctx), None);
    assert!(!module.is_empty(), "a declared function is content");

    let globals_only = ctx.open_module("globals_only");
    globals_only.declare_global("g", ctx.types().int(IntBits::B32));
    assert!(!globals_only.is_empty(), "a declared global is content too");
}
