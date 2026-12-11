//! Post-link cleanup passes. They run after
//! `Compiler::link_extra_bitcodes` folds `stdlib.bc` in, and straddle LLVM's
//! `default<OX>` pipeline: all but one work on its **input**, and
//! [`normalize_module_attrs`] re-asserts its attribute invariants on the
//! pipeline's **output**, which is the last stage that can contradict them.

use std::collections::HashSet;

use axle_common::abi::fn_name;

use axle_codegen_llvm_kernel::annotate::{self, AttrKind};
use axle_codegen_llvm_kernel::module::{
    Linkage, Module, LL_ATTR_PROBE_STACK, LL_PROBE_STACK_INLINE_ASM,
};
use axle_codegen_lowering::labels;
use axle_codegen_lowering::shared_state;
use axle_codegen_lowering::units::{BodyRole, UnitPlan};

use axle_common::target::Target;

/// Demote every non-exported **defined** function and global from `External`
/// to `Internal`, so the following `globaldce` can delete the ones no reachable
/// code references. The folded-in stdlib bodies and their data (vtables, RTTI,
/// string pools) are `External` at the link boundary, and `globaldce` never
/// drops an `External` definition.
///
/// Left alone: `main` (the entry point); declarations and initializer-less
/// globals (an internal global with no definition is invalid IR and breaks the
/// link); anything in `exported`, which another object of the same binary
/// resolves against (`link_visible_symbols`); anything already non-`External`.
pub(crate) fn internalize_post_link(module: &Module<'_>, exported: &HashSet<String>) {
    for f in module.functions() {
        if f.block_count() == 0 {
            continue;
        }
        if f.name() == fn_name::MAIN {
            continue;
        }

        // An `extern "C"` export is defined here *for* something outside the
        // module; internalizing it lets `globaldce` delete a symbol whose only
        // caller is not in this module, surfacing as a consumer link failure.
        if exported.contains(f.name().as_str()) {
            continue;
        }
        if !matches!(f.linkage(), Linkage::External) {
            continue;
        }
        f.set_linkage(Linkage::Internal);
    }
    for g in module.globals() {
        // No initializer means an extern declaration: keep its
        // `External` linkage so lld resolves it against the defining
        // TU — an internal global must carry a definition.
        if g.initializer().is_none() {
            continue;
        }

        // A global the rest of the binary references: this module holds the
        // one definition, so demoting it lets `globaldce` delete what the
        // other modules resolve against.
        if exported.contains(g.name().as_str()) {
            continue;
        }
        if !matches!(g.linkage(), Linkage::External) {
            continue;
        }
        g.set_linkage(Linkage::Internal);
    }
}

/// Delete every `declare`-only function nothing in `module` references.
///
/// Eager prelude synthesis and the unconditional bitcode merge pull in
/// externs the program never calls; erasing them keeps the IR readable and
/// shortens the `-O0` walk. Safe at every level: the erase refuses a function
/// anything still names, and the linker resolves genuine references through
/// the staticlibs.
pub(crate) fn prune_dead_externals(module: &Module<'_>) {
    // The deletion list is materialised before the first erasure: a walk over a
    // module's functions is invalidated by removing one of them.
    let declarations: Vec<_> = module
        .functions()
        .filter(|f| f.block_count() == 0)
        .collect();
    for f in declarations {
        f.erase_if_unused();
    }
}

/// Put every defined function in its own `.text.<name>` section — the manual
/// equivalent of `-ffunction-sections`, which the kernel's `build_machine` does
/// not expose — so ELF's `--gc-sections` can drop an unreferenced one and
/// `--icf` fold identical ones.
///
/// **Functions only.** A global may be thread-local (`SHF_TLS`); naming its
/// section `.data.<name>` keeps the flag in a section the linker merges into
/// `.data` with incompatible flags, and the link fails.
///
/// **ELF only**: COFF has no `--gc-sections` and Mach-O's `-dead_strip` is
/// already subsection-granular; the caller gates on `Target::is_linux`.
/// Declarations and functions that already chose a section are skipped; the
/// suffix is the mangled name, so the object stays reproducible.
pub(crate) fn apply_section_partitioning(module: &Module<'_>) {
    for f in module.functions() {
        if f.block_count() == 0 || f.section().is_some() {
            continue;
        }
        f.set_section(&labels::ll_text_section(&f.name()));
    }
}

/// Make every body in `module` probe a large frame when `target` asks for it
/// ([`Target::probes_its_own_stack`]).
///
/// The one stamping point, on the finished module rather than at each
/// declaration: a task's first frame is a synthesised thunk and the folded
/// stdlib bodies were built for the host, so neither goes through a
/// declaration-time plan. Called by `prepare_user_module` and, for the bitcode
/// path that never reaches it, by `compile_hir_to_bitcode`. A function already
/// carrying the attribute is left as it is.
pub(crate) fn stamp_stack_probes(module: &Module<'_>, target: &Target) {
    if target.probes_its_own_stack() {
        module
            .stamp_string_attribute_on_definitions(LL_ATTR_PROBE_STACK, LL_PROBE_STACK_INLINE_ASM);
    }
}

/// Give every body in `module` an unwind table (`uwtable`).
///
/// On **every** target, as clang and Rust do: the table is what makes a stack
/// walk through an Axle frame possible — naming the calls in a crash dump, and
/// letting an exception unwind across an `extern "C"` boundary into Axle code.
/// Stamped on the finished module rather than at each declaration, because a
/// task's first frame is a synthesised thunk and the folded stdlib bodies were
/// built elsewhere; neither goes through a declaration-time plan. A body
/// already carrying the attribute is left as it is.
pub(crate) fn stamp_unwind_tables(module: &Module<'_>) {
    module.stamp_enum_attribute_on_definitions(AttrKind::Uwtable);
}

/// Re-assert the two attribute invariants a later pass can break: the entry
/// point is not `cold`, and a pad-less body carries no personality. It runs
/// **after** LLVM's `default<O…>` pipeline, which is where both are inferred —
/// see `attrs-fn.md`, including why `noreturn` is never stripped (a fact about
/// the body, true of `main` too).
pub(crate) fn normalize_module_attrs(module: &Module<'_>) {
    for f in module.functions() {
        // A declaration is another module's body: its attributes describe a
        // definition this pass cannot see, so it is left as declared.
        if f.block_count() == 0 {
            continue;
        }
        if f.name() == fn_name::MAIN {
            annotate::remove_fn_attr(f, AttrKind::Cold);
        }
        if f.has_personality() && !f.has_eh_pad() {
            f.clear_personality();
        }
    }
}

/// Every symbol `internalize_post_link` must leave visible to the linker.
///
/// Two sources, and they answer different questions:
///
/// * **`extern "C"` exports** — this program defines the symbol *for* something
///   outside it. Read off the HIR rather than recovered from the module,
///   because the decision to export is sema's and the LLVM symbol is only its
///   consequence — and because `@link(symbol = …)` means the emitted name is not
///   always the declared one.
/// * **The unit's own definitions**, when the program is split across codegen
///   units. Another unit calls them through a `declare`, so demoting them here
///   would leave that call resolving against nothing. A whole-program unit adds
///   none of these: there is no other unit, and internalising every ordinary
///   function is precisely what lets `globaldce` drop the unreached stdlib.
///
/// The binary's [shared module state](shared_state) is in the set for the same
/// reason: the owning unit defines those globals `external`, and demoting them
/// lets `globaldce` delete what the other units resolve against.
pub(crate) fn link_visible_symbols(
    hir: &axle_hir::program::HirProgram,
    unit: &UnitPlan,
) -> HashSet<String> {
    let mut names: HashSet<String> = hir
        .functions
        .iter()
        .filter(|f| f.c_export)
        .map(|f| f.linked_symbol().to_owned())
        .collect();
    if !unit.is_whole_program() {
        names.extend(
            hir.functions
                .iter()
                .enumerate()
                // Owned only: a replicated body is `internal` in every unit,
                // which this pass leaves alone anyway.
                .filter(|(i, _)| unit.bodies.role(*i) == BodyRole::Owned)
                .map(|(_, f)| f.linked_symbol().to_owned()),
        );
        names.extend(shared_state::SYMBOLS.iter().map(|s| (*s).to_string()));
    }
    names
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_common::IntBits;

    use axle_codegen_llvm_kernel::calls::{CallArgs, FnParams};
    use axle_codegen_llvm_kernel::ir::Context;
    use axle_codegen_llvm_kernel::module::{Linkage, Module};

    use axle_common::target::{Arch, Platform, Target};

    use axle_codegen_llvm_kernel::widths::SignFill;

    use super::{
        apply_section_partitioning, internalize_post_link, link_visible_symbols,
        normalize_module_attrs, prune_dead_externals, stamp_stack_probes, stamp_unwind_tables,
    };

    /// `prune_dead_externals` deletes exactly the bodyless declares with
    /// no remaining uses: a *used* declare is kept (an operand dangle
    /// would be UB), a defined function is kept, and an *unused* declare
    /// is dropped. Locks the invariant the erase door's guard assumes —
    /// prune never touches a live symbol.
    #[test]
    fn test_prune_dead_externals_drops_only_unused_declares() {
        let ctx = Context::new();
        let module = ctx.open_module("prune_probe");
        let fn_ty = FnParams::new().fn_type_void(ctx.types());

        // (a) a declare that IS used by a defined caller.
        let used_decl = module.declare_function("used_decl", fn_ty, None);
        // (b) a declare with no uses anywhere.
        let _unused_decl = module.declare_function("unused_decl", fn_ty, None);
        // (c) a defined function that calls (a).
        let caller = module.declare_function("caller", fn_ty, None);
        let builder = ctx.open_builder();
        let ir = builder.ir();
        ir.position(ir.append_in(caller, "entry"));
        ir.call(used_decl, &CallArgs::new(), "")
            .expect("call must build");
        ir.ret(None).expect("ret must build");

        prune_dead_externals(&module);

        assert!(
            module.function("used_decl").is_some(),
            "a used declare must survive prune"
        );
        assert!(
            module.function("caller").is_some(),
            "a defined function must survive prune"
        );
        assert!(
            module.function("unused_decl").is_none(),
            "an unused declare must be deleted by prune"
        );
        module.verify().expect("module must verify after prune");
    }

    /// `apply_section_partitioning` names every *defined function*'s
    /// section after its own name (`.text.<name>`), leaves a bodyless
    /// declare untouched, and — crucially — **never touches a global**
    /// (a thread-local global in a `.data.*` section breaks the ELF link).
    /// Host-independent: it only sets a string attribute, so it validates
    /// the mechanism on any platform (the pipeline gates the call on ELF).
    #[test]
    fn test_apply_section_partitioning_sections_functions_not_globals() {
        let ctx = Context::new();
        let module = ctx.open_module("sections_probe");
        let fn_ty = FnParams::new().fn_type_void(ctx.types());
        let i32_ty = ctx.types().int(IntBits::B32);

        // (a) a defined function → `.text.<name>`.
        let defined = module.declare_function("myfn", fn_ty, None);
        let builder = ctx.open_builder();
        let ir = builder.ir();
        ir.position(ir.append_in(defined, "entry"));
        ir.ret(None).expect("ret must build");

        // (b) a bodyless declare → no section.
        let declare = module.declare_function("extern_fn", fn_ty, None);

        // (c) a defined global — must be LEFT ALONE (data-sections is unsafe:
        // a thread-local would land in `.data.*` with a TLS flag conflict).
        let g = module.declare_global("myvar", i32_ty);
        g.set_initializer(i32_ty.const_bits(0, SignFill::Zeroed));

        apply_section_partitioning(&module);

        assert_eq!(
            defined.section().as_deref(),
            Some(".text.myfn"),
            "a defined function must land in its own .text section"
        );
        assert!(
            declare.section().is_none(),
            "a bodyless declare must not get a section"
        );
        assert!(
            g.section().is_none(),
            "a global must never be sectioned (TLS flag-conflict hazard)"
        );
        module
            .verify()
            .expect("module must verify after partitioning");
    }

    /// A body that never went through a declaration-time plan — a synthesised
    /// helper, a function folded in from a host-built blob — is stamped too, on
    /// a unix target and only there; a bodyless declaration stays bare because
    /// the attribute describes a body.
    #[test]
    fn test_stamp_stack_probes_covers_every_definition_on_unix_only() {
        fn build<'ctx>(ctx: &'ctx Context, name: &str) -> Module<'ctx> {
            let module = ctx.open_module(name);
            let fn_ty = FnParams::new().fn_type_void(ctx.types());
            let builder = ctx.open_builder();
            let ir = builder.ir();
            for body in ["first", "second"] {
                let f = module.declare_function(body, fn_ty, None);
                ir.position(ir.append_in(f, "entry"));
                ir.ret(None).expect("ret must build");
            }
            module.declare_function("extern_fn", fn_ty, None);
            module
        }

        let ctx = Context::new();
        let unix = build(&ctx, "probe_unix");
        stamp_stack_probes(
            &unix,
            &Target {
                os: Platform::Linux,
                arch: Arch::X86_64,
            },
        );
        let ir = unix.ir_text();
        assert_eq!(
            ir.matches("define void @").count(),
            2,
            "both bodies must be defined; got:\n{ir}"
        );
        assert!(
            ir.lines()
                .filter(|l| l.starts_with("define "))
                .all(|l| l.contains(" #")),
            "every definition must carry the attribute group; got:\n{ir}"
        );
        assert!(
            ir.lines()
                .filter(|l| l.starts_with("declare "))
                .all(|l| !l.contains(" #")),
            "a declaration must stay bare; got:\n{ir}"
        );
        assert!(ir.contains("\"probe-stack\"=\"inline-asm\""), "got:\n{ir}");

        let windows = build(&ctx, "probe_windows");
        stamp_stack_probes(
            &windows,
            &Target {
                os: Platform::Windows,
                arch: Arch::X86_64,
            },
        );
        assert!(
            !windows.ir_text().contains("\"probe-stack\""),
            "a Windows target relies on __chkstk"
        );
    }

    /// `stamp_unwind_tables` gives every **definition** `uwtable`, leaves a
    /// bodyless declaration bare, and is idempotent — a second call leaves the
    /// module's text unchanged.
    #[test]
    fn test_stamp_unwind_tables_covers_definitions_only_and_is_idempotent() {
        let ctx = Context::new();
        let module = ctx.open_module("unwind_probe");
        let fn_ty = FnParams::new().fn_type_void(ctx.types());
        let builder = ctx.open_builder();
        let ir = builder.ir();
        for body in ["first", "second"] {
            let f = module.declare_function(body, fn_ty, None);
            ir.position(ir.append_in(f, "entry"));
            ir.ret(None).expect("ret must build");
        }
        module.declare_function("extern_fn", fn_ty, None);

        stamp_unwind_tables(&module);
        let once = module.ir_text();
        stamp_unwind_tables(&module);
        let twice = module.ir_text();

        assert_eq!(
            once.matches("define void @").count(),
            2,
            "both bodies must be defined; got:\n{once}"
        );
        assert!(
            once.contains("uwtable"),
            "a defined body must carry the unwind table; got:\n{once}"
        );
        assert!(
            once.lines()
                .filter(|l| l.starts_with("define "))
                .all(|l| l.contains(" #")),
            "every definition must reference the attribute group; got:\n{once}"
        );
        assert!(
            once.lines()
                .filter(|l| l.starts_with("declare "))
                .all(|l| !l.contains(" #")),
            "a declaration must stay bare; got:\n{once}"
        );
        // Idempotency: LLVM may fold identical attribute groups, so the token
        // count is not one-per-body — but a second stamp must not change the
        // text at all.
        assert_eq!(
            twice, once,
            "a second stamp must add nothing (idempotent); got:\n{twice}"
        );
        module
            .verify()
            .expect("module must verify with uwtable stamped");
    }

    /// `internalize_post_link` demotes a *defined* `External` global to
    /// `Internal` (so `globaldce` can drop it if dead), while leaving an
    /// `External` **declaration** (no initializer — an extern reference
    /// lld must still resolve) and an already-non-`External` global
    /// untouched. Locks the global-side skip logic the module doc states.
    #[test]
    fn test_internalize_post_link_globals_demotes_defined_skips_extern_and_internal() {
        let ctx = Context::new();
        let module = ctx.open_module("globals_probe");
        let i32_ty = ctx.types().int(IntBits::B32);
        let zero = i32_ty.const_bits(0, SignFill::Zeroed);

        // (a) External + initializer → a defined, exported global
        // (a stdlib vtable / RTTI / string-pool shape) → demote to Internal.
        let defined_ext = module.declare_global("defined_ext", i32_ty);
        defined_ext.set_initializer(zero);

        // (b) External + no initializer → an extern declaration → kept.
        let extern_decl = module.declare_global("extern_decl", i32_ty);

        // (c) Private + initializer → codegen chose the linkage → kept.
        let private_def = module.declare_global("private_def", i32_ty);
        private_def.set_initializer(zero);
        private_def.set_linkage(Linkage::Private);

        internalize_post_link(&module, &HashSet::new());

        assert!(
            matches!(defined_ext.linkage(), Linkage::Internal),
            "a defined External global must be demoted to Internal"
        );
        assert!(
            matches!(extern_decl.linkage(), Linkage::External),
            "an External declaration (no initializer) must stay External"
        );
        assert!(
            matches!(private_def.linkage(), Linkage::Private),
            "a non-External global must be left as codegen chose it"
        );
        module
            .verify()
            .expect("module must verify after internalize");
    }

    /// A non-void body whose every path leaves without returning keeps its
    /// `noreturn`. This is the control the pass must not break: `noreturn` is
    /// a fact about the body — the call does not come back — and the declared
    /// return type says nothing about it. Stripping it here would cost every
    /// caller the knowledge that the call ends control flow.
    #[test]
    fn test_normalize_module_attrs_keeps_noreturn_on_a_non_void_body_that_never_returns() {
        let ctx = Context::new();
        let ir = r#"define i32 @throws_only() #0 { unreachable }
attributes #0 = { noreturn }
"#;
        let module = ctx
            .parse_ir(ir.as_bytes(), "noreturn_control")
            .expect("the fixture must parse");
        assert!(
            module
                .function("throws_only")
                .expect("the fixture defines it")
                .text()
                .contains("noreturn"),
            "the fixture must start with noreturn present"
        );

        normalize_module_attrs(&module);

        assert!(
            module
                .function("throws_only")
                .expect("the fixture defines it")
                .text()
                .contains("noreturn"),
            "a non-void body that never returns keeps its true noreturn"
        );
    }

    /// `cold` leaves the entry point and stays on every other function; the
    /// `noreturn` both carry stays put. The control halves are what say the
    /// rule is about `cold` on the entry point and not a blanket strip — and
    /// that a true `noreturn` on a never-returning body, `main` included, is
    /// left alone.
    #[test]
    fn test_normalize_module_attrs_drops_cold_from_the_entry_point() {
        let ctx = Context::new();
        let ir = r#"define i32 @main() #0 { unreachable }
define void @cold_helper() #1 { unreachable }
attributes #0 = { cold noreturn }
attributes #1 = { cold noreturn }
"#;
        let module = ctx
            .parse_ir(ir.as_bytes(), "cold_probe")
            .expect("the fixture must parse");
        let main_text = || {
            module
                .function("main")
                .expect("the fixture defines it")
                .text()
        };
        assert!(
            main_text().contains("cold") && main_text().contains("noreturn"),
            "the fixture must start with both attributes present"
        );

        normalize_module_attrs(&module);

        assert!(
            !main_text().contains("cold"),
            "the program entry point is not cold"
        );
        assert!(
            main_text().contains("noreturn"),
            "main's body never returns, so its noreturn is true and is kept"
        );
        let helper_text = module
            .function("cold_helper")
            .expect("the fixture defines it")
            .text();
        assert!(
            helper_text.contains("cold"),
            "an ordinary always-throwing helper keeps cold"
        );
        assert!(
            helper_text.contains("noreturn"),
            "an ordinary body that never returns keeps noreturn"
        );
    }

    /// A personality on a body with no EH pad is cleared; one on a body that
    /// **does** hold a `landingpad` is kept. The padding half is the
    /// non-vacuity: the clear is conditioned on the absence of a pad, not a
    /// blanket strip, so a real EH edge would survive.
    #[test]
    fn test_normalize_module_attrs_clears_a_personality_with_no_eh_pad() {
        let ctx = Context::new();
        let ir = r#"declare i32 @__CxxFrameHandler3(...)
declare void @may_throw()
define void @bare() personality ptr @__CxxFrameHandler3 { ret void }
define void @padded() personality ptr @__CxxFrameHandler3 {
entry:
  invoke void @may_throw() to label %ok unwind label %lpad
ok:
  ret void
lpad:
  %lp = landingpad i32 cleanup
  ret void
}
"#;
        let module = ctx
            .parse_ir(ir.as_bytes(), "personality_probe")
            .expect("the fixture must parse");
        assert!(
            module
                .function("bare")
                .expect("the fixture defines it")
                .has_personality(),
            "the fixture must start with the vestigial personality present"
        );

        normalize_module_attrs(&module);

        assert!(
            !module
                .function("bare")
                .expect("the fixture defines it")
                .has_personality(),
            "a body with no EH pad carries no personality"
        );
        assert!(
            module
                .function("padded")
                .expect("the fixture defines it")
                .has_personality(),
            "a body with a landingpad keeps its personality"
        );
    }

    /// A name in the exported set keeps its linkage, and the identical
    /// function without it does not. The pair is the assertion: a test on
    /// the exemption alone would pass over a build that had stopped
    /// internalizing anything at all.
    #[test]
    fn test_internalize_post_link_keeps_an_exported_function_external() {
        let ctx = Context::new();
        let module = ctx.open_module("exports");
        let i32_ty = ctx.types().int(IntBits::B32);
        let fn_ty = FnParams::new().fn_type(i32_ty);

        let exported = module.declare_function("axle_add", fn_ty, None);
        let ordinary = module.declare_function("helper", fn_ty, None);
        for f in [exported, ordinary] {
            let builder = ctx.open_builder();
            let ir = builder.ir();
            ir.position(ir.append_in(f, "entry"));
            ir.ret(Some(i32_ty.const_zero().into()))
                .expect("ret must build");
        }

        let mut names = HashSet::new();
        names.insert("axle_add".to_string());
        internalize_post_link(&module, &names);

        assert!(
            matches!(exported.linkage(), Linkage::External),
            "an exported function must stay visible to the linker"
        );
        assert!(
            matches!(ordinary.linkage(), Linkage::Internal),
            "and one nobody exported must not"
        );
    }

    /// A whole-program build has no other unit to call into, so only the C
    /// exports stay visible; the owned bodies and the shared state are free for
    /// `globaldce` to drop.
    #[test]
    fn test_link_visible_symbols_whole_program_keeps_only_c_exports() {
        let mut hir = axle_hir::program::HirProgram::default();
        let mut exported = axle_hir::program::HirFunction::placeholder(
            "axle_api".to_string(),
            axle_diagnostics::Span::dummy(),
        );
        exported.c_export = true;
        hir.push_function(exported);
        hir.push_function(axle_hir::program::HirFunction::placeholder(
            "helper".to_string(),
            axle_diagnostics::Span::dummy(),
        ));

        let names = link_visible_symbols(
            &hir,
            &axle_codegen_lowering::units::UnitPlan::whole_program(),
        );
        assert!(names.contains("axle_api"));
        assert!(!names.contains("helper"));
        assert!(!names.contains(axle_codegen_lowering::shared_state::SYMBOLS[0]));
    }

    /// A split unit must keep what another unit calls: the bodies it owns and
    /// the binary's shared state. A body another unit owns is defined elsewhere,
    /// so this unit's view of it is not something to keep visible.
    #[test]
    fn test_link_visible_symbols_split_unit_keeps_owned_bodies_and_shared_state() {
        use axle_codegen_lowering::units::{BodyRole, BodySelection, UnitPlan};

        let mut hir = axle_hir::program::HirProgram::default();
        hir.push_function(axle_hir::program::HirFunction::placeholder(
            "owned_fn".to_string(),
            axle_diagnostics::Span::dummy(),
        ));
        hir.push_function(axle_hir::program::HirFunction::placeholder(
            "other_fn".to_string(),
            axle_diagnostics::Span::dummy(),
        ));
        let split = UnitPlan {
            bodies: BodySelection::Selected(vec![BodyRole::Owned, BodyRole::Absent].into()),
            ..Default::default()
        };

        let names = link_visible_symbols(&hir, &split);
        assert!(names.contains("owned_fn"));
        assert!(!names.contains("other_fn"));
        assert!(names.contains(axle_codegen_lowering::shared_state::SYMBOLS[0]));
    }

    /// The entry point stays external although it is defined here and nothing in the
    /// module names it: the linker starts the program at it.
    #[test]
    fn test_internalize_post_link_leaves_the_entry_point_external() {
        use axle_common::abi::fn_name;

        let ctx = Context::new();
        let module = ctx.open_module("entry_probe");
        let fn_ty = FnParams::new().fn_type_void(ctx.types());
        let entry_point = module.declare_function(fn_name::MAIN, fn_ty, None);
        let helper = module.declare_function("helper", fn_ty, None);
        for f in [entry_point, helper] {
            let builder = ctx.open_builder();
            let ir = builder.ir();
            ir.position(ir.append_in(f, "entry"));
            ir.ret(None).expect("ret must build");
        }

        internalize_post_link(&module, &HashSet::new());

        assert!(
            matches!(entry_point.linkage(), Linkage::External),
            "the program entry point must stay external"
        );
        assert!(
            matches!(helper.linkage(), Linkage::Internal),
            "an ordinary defined function nobody exports must be demoted"
        );
    }

    /// A declaration names a body another module defines; demoting it would leave the
    /// linker with no symbol to resolve against.
    #[test]
    fn test_internalize_post_link_leaves_a_declaration_external() {
        let ctx = Context::new();
        let module = ctx.open_module("declaration_probe");
        let fn_ty = FnParams::new().fn_type_void(ctx.types());
        let declared = module.declare_function("elsewhere", fn_ty, None);

        internalize_post_link(&module, &HashSet::new());

        assert!(
            matches!(declared.linkage(), Linkage::External),
            "a bodyless declaration must keep its external linkage"
        );
    }

    /// A function whose linkage codegen chose on purpose is not demoted, even though it
    /// has a body and is not exported.
    #[test]
    fn test_internalize_post_link_keeps_a_private_function_private() {
        let ctx = Context::new();
        let module = ctx.open_module("private_probe");
        let fn_ty = FnParams::new().fn_type_void(ctx.types());
        let local = module.declare_function("local_only", fn_ty, None);
        local.set_linkage(Linkage::Private);
        let builder = ctx.open_builder();
        let ir = builder.ir();
        ir.position(ir.append_in(local, "entry"));
        ir.ret(None).expect("ret must build");

        internalize_post_link(&module, &HashSet::new());

        assert!(
            matches!(local.linkage(), Linkage::Private),
            "a non-external function must be left as codegen chose it"
        );
    }

    /// A defined global another object resolves against keeps its external linkage,
    /// while an unexported defined global beside it is demoted.
    #[test]
    fn test_internalize_post_link_keeps_an_exported_global_external() {
        let ctx = Context::new();
        let module = ctx.open_module("exported_global_probe");
        let i32_ty = ctx.types().int(IntBits::B32);
        let zero = i32_ty.const_bits(0, SignFill::Zeroed);
        let shared = module.declare_global("shared_table", i32_ty);
        shared.set_initializer(zero);
        let scratch = module.declare_global("scratch", i32_ty);
        scratch.set_initializer(zero);

        let mut exported = HashSet::new();
        exported.insert("shared_table".to_string());
        internalize_post_link(&module, &exported);

        assert!(
            matches!(shared.linkage(), Linkage::External),
            "an exported global must stay visible to the other objects"
        );
        assert!(
            matches!(scratch.linkage(), Linkage::Internal),
            "an unexported defined global must be demoted"
        );
    }

    /// A function that already chose its section keeps it: the partition names only
    /// the functions nobody placed by hand.
    #[test]
    fn test_apply_section_partitioning_keeps_a_section_already_chosen() {
        let ctx = Context::new();
        let module = ctx.open_module("chosen_section_probe");
        let fn_ty = FnParams::new().fn_type_void(ctx.types());
        let placed = module.declare_function("placed", fn_ty, None);
        placed.set_section(".text.hot");
        let builder = ctx.open_builder();
        let ir = builder.ir();
        ir.position(ir.append_in(placed, "entry"));
        ir.ret(None).expect("ret must build");

        apply_section_partitioning(&module);

        assert_eq!(
            placed.section().as_deref(),
            Some(".text.hot"),
            "a section chosen before partitioning must survive it"
        );
    }

    /// A C export stays visible in every unit, including a unit that does not emit its
    /// body: the caller in another unit resolves the name whichever unit defines it.
    #[test]
    fn test_link_visible_symbols_split_unit_keeps_a_c_export_it_does_not_own() {
        use axle_codegen_lowering::units::{BodyRole, BodySelection, UnitPlan};

        let mut hir = axle_hir::program::HirProgram::default();
        let mut exported = axle_hir::program::HirFunction::placeholder(
            "axle_api".to_string(),
            axle_diagnostics::Span::dummy(),
        );
        exported.c_export = true;
        hir.push_function(exported);
        let split = UnitPlan {
            bodies: BodySelection::Selected(vec![BodyRole::Absent].into()),
            ..Default::default()
        };

        let names = link_visible_symbols(&hir, &split);
        assert!(
            names.contains("axle_api"),
            "a C export must be visible from every unit"
        );
    }

    /// A replicated body is internal in every unit, so no other unit calls it by name
    /// and this unit does not keep it visible.
    #[test]
    fn test_link_visible_symbols_split_unit_drops_a_replicated_body() {
        use axle_codegen_lowering::units::{BodyRole, BodySelection, UnitPlan};

        let mut hir = axle_hir::program::HirProgram::default();
        hir.push_function(axle_hir::program::HirFunction::placeholder(
            "inlined_helper".to_string(),
            axle_diagnostics::Span::dummy(),
        ));
        let split = UnitPlan {
            bodies: BodySelection::Selected(vec![BodyRole::Replicated].into()),
            ..Default::default()
        };

        let names = link_visible_symbols(&hir, &split);
        assert!(
            !names.contains("inlined_helper"),
            "a replicated body is internal to each unit and must not be exported"
        );
    }

    /// The name another object links against is the native symbol, which `@link` can
    /// make differ from the Axle name, so the set carries the native one.
    #[test]
    fn test_link_visible_symbols_names_the_native_link_symbol_of_an_owned_body() {
        use axle_codegen_lowering::units::{BodyRole, BodySelection, UnitPlan};

        let mut hir = axle_hir::program::HirProgram::default();
        let mut owned = axle_hir::program::HirFunction::placeholder(
            "axle_owned".to_string(),
            axle_diagnostics::Span::dummy(),
        );
        owned.link_symbol = Some("native_side".to_string());
        hir.push_function(owned);
        let split = UnitPlan {
            bodies: BodySelection::Selected(vec![BodyRole::Owned].into()),
            ..Default::default()
        };

        let names = link_visible_symbols(&hir, &split);
        assert!(
            names.contains("native_side"),
            "the linked native symbol must be the one kept visible"
        );
        assert!(
            !names.contains("axle_owned"),
            "the Axle name is not the symbol another object links against"
        );
    }
}
