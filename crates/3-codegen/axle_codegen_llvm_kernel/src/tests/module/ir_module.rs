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

/// LLVM keeps one name per symbol, so a second declaration under a taken name is
/// renamed apart rather than merged into the first; the name still resolves to the
/// first declaration.
#[test]
fn test_declare_function_under_a_taken_name_yields_a_second_renamed_symbol() {
    let ctx = Context::new();
    let module = ctx.open_module("twins");
    let first = module.declare_function("twin", void_fn(&ctx), None);
    let second = module.declare_function("twin", void_fn(&ctx), None);

    assert_eq!(
        module.function("twin"),
        Some(first),
        "the name keeps resolving to the first declaration"
    );
    assert_ne!(
        second.name(),
        "twin",
        "the second symbol must be renamed apart"
    );
    assert_eq!(
        module.functions().count(),
        2,
        "both declarations are kept, not merged"
    );
}

/// `first_function` is the head of the module's function list: nothing on an empty
/// module, and the earliest declaration once there are some.
#[test]
fn test_first_function_is_none_when_empty_and_the_earliest_declaration_otherwise() {
    let ctx = Context::new();
    let module = ctx.open_module("order");
    assert!(
        module.first_function().is_none(),
        "a fresh module has no function"
    );

    module.declare_function("alpha", void_fn(&ctx), None);
    module.declare_function("beta", void_fn(&ctx), None);

    assert_eq!(
        module.first_function().map(|f| f.name()),
        Some("alpha".to_string()),
        "the earliest declaration heads the list"
    );
}

/// `functions` lists what the module declares as well as what it defines: an
/// external declaration is a function the linker must resolve, so it is listed.
#[test]
fn test_functions_lists_declarations_as_well_as_definitions() {
    let ctx = Context::new();
    let module = ctx.open_module("mixed");
    module.declare_function("decl", void_fn(&ctx), None);
    let def = module.declare_function("def", void_fn(&ctx), None);
    give_body(&ctx.open_builder(), def);

    let names: Vec<String> = module.functions().map(|f| f.name()).collect();

    assert!(
        names.contains(&"decl".to_string()),
        "a declaration is listed: {names:?}"
    );
    assert!(
        names.contains(&"def".to_string()),
        "a definition is listed: {names:?}"
    );
}

/// The attribute stamp reaches a definition and leaves a declaration bare: a
/// declaration's body belongs to another module, so it carries nothing of this one's.
#[test]
fn test_stamp_string_attribute_marks_definitions_and_leaves_declarations_bare() {
    let ctx = Context::new();
    let module = ctx.open_module("stamp");
    let builder = ctx.open_builder();
    let decl = module.declare_function("decl", void_fn(&ctx), None);
    let def = module.declare_function("def", void_fn(&ctx), None);
    give_body(&builder, def);

    module.stamp_string_attribute_on_definitions("axle.test", "yes");

    assert!(
        !decl.text().contains('#'),
        "a declaration must not reference an attribute group:\n{}",
        module.ir_text()
    );
    assert!(
        module.ir_text().contains("\"axle.test\"=\"yes\""),
        "the definition must carry the stamp:\n{}",
        module.ir_text()
    );
}

/// A flag name nothing stamped is absent, and stamping one name does not make another
/// present.
#[test]
fn test_has_flag_is_false_for_a_name_never_stamped() {
    let ctx = Context::new();
    let module = ctx.open_module("flag_names");
    let level = ctx
        .types()
        .int(IntBits::B32)
        .const_bits(1, SignFill::Zeroed);

    module.set_flag_once("seen", level);

    assert!(module.has_flag("seen"), "the stamped flag is recorded");
    assert!(
        !module.has_flag("never"),
        "a name that was never stamped is not recorded"
    );
}

/// A global is found by its name, and an unknown name finds nothing.
#[test]
fn test_global_lookup_finds_a_declared_global_and_misses_an_unknown_name() {
    let ctx = Context::new();
    let module = ctx.open_module("lookup");
    assert!(module.global("absent").is_none());

    let cfg = module.declare_global("cfg", ctx.types().int(IntBits::B32));

    assert_eq!(module.global("cfg"), Some(cfg));
    assert_eq!(cfg.name(), "cfg");
}

/// A declared global has no contents until an initialiser is installed: until then it
/// is storage another unit defines, not a definition of its own.
#[test]
fn test_a_declared_global_has_no_initializer_until_one_is_set() {
    let ctx = Context::new();
    let module = ctx.open_module("initializers");
    let slot = module.declare_global("slot", ctx.types().int(IntBits::B32));
    assert!(
        slot.initializer().is_none(),
        "a declaration has no initialiser"
    );

    slot.set_initializer(
        ctx.types()
            .int(IntBits::B32)
            .const_bits(9, SignFill::Zeroed),
    );

    assert!(
        slot.initializer().is_some(),
        "an installed initialiser is the global's contents"
    );
}

/// A section is absent until one is named, and naming one is what the linker reads.
#[test]
fn test_section_is_none_until_one_is_set_on_a_function() {
    let ctx = Context::new();
    let module = ctx.open_module("sections");
    let hot = module.declare_function("hot", void_fn(&ctx), None);
    assert_eq!(hot.section(), None, "no section is named yet");

    hot.set_section(".text.axle.hot");

    assert_eq!(hot.section(), Some(".text.axle.hot".to_string()));
}
