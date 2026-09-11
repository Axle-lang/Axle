//! Post-link cleanup passes — run after
//! `Compiler::link_extra_bitcodes` folds `stdlib.bc` in, before
//! LLVM's `default<OX>` pipeline.

use std::collections::HashSet;

use inkwell::module::{Linkage, Module};
use inkwell::values::BasicValue;

use axle_common::abi::fn_name;

use crate::hir_codegen::shared_state;
use crate::labels;
use crate::units::{BodyRole, UnitPlan};

/// Demote every non-exported **defined** symbol — functions and
/// module-scope globals — from `Linkage::External` to
/// `Linkage::Internal`, so the following `globaldce` can delete the
/// ones no reachable code references. With the stdlib bitcode just
/// folded in via `link_in_module`, the pre-monomorphised stdlib
/// bodies (HashMap × 12 instantiations, every prelude facade) and
/// their data (vtables, RTTI / type-info, constant string pools) stay
/// `External` at the link boundary — and `globaldce` won't drop an
/// `External` def. After this pass it can delete the ones the user
/// never reaches, functions and their backing globals alike.
///
/// Functions: `main` keeps `External` (the executable entry point);
/// `declare`-only functions (`count_basic_blocks == 0`) are skipped —
/// externs to `axle_runtime` / libc whose linkage lld needs at the
/// object step; anything already non-`External` is left as codegen
/// chose it (`Internal` / `Private` / `LinkOnce` — e.g.
/// `@axle_hash_seed` or per-fn helper thunks).
///
/// Globals: a global with no initializer is a `declare`-only extern
/// reference to data defined in another TU — internalizing it would
/// leave an internal global with no definition (invalid IR) and break
/// the link, so it is skipped. A global named in `exported` is skipped for the
/// mirror reason: another module of the same binary resolves against this
/// definition. As with functions, an already non-`External` global is left
/// untouched.
///
/// Safe because every symbol another object of the same binary resolves
/// against is in `exported` (`link_visible_symbols`): the unit's own owned
/// definitions, the `extern "C"` exports, and the binary's shared module
/// state. What is left is referenced by this module alone, and a
/// single-module build exports nothing but `main` and the C exports.
pub(crate) fn internalize_post_link(module: &Module<'_>, exported: &HashSet<String>) {
    for f in module.get_functions() {
        if f.count_basic_blocks() == 0 {
            continue;
        }
        if f.get_name().to_str() == Ok(fn_name::MAIN) {
            continue;
        }
        // An `extern "C"` export is defined here *for* something outside the
        // module. Internalizing it would let `globaldce` delete a symbol
        // whose only caller is, by construction, not in this module — and
        // the failure surfaces as a missing symbol at the consumer's link,
        // one build step away from the decision that caused it.
        if f.get_name().to_str().is_ok_and(|n| exported.contains(n)) {
            continue;
        }
        if !matches!(f.get_linkage(), Linkage::External) {
            continue;
        }
        f.set_linkage(Linkage::Internal);
    }
    for g in module.get_globals() {
        // No initializer means an extern declaration: keep its
        // `External` linkage so lld resolves it against the defining
        // TU — an internal global must carry a definition.
        if g.get_initializer().is_none() {
            continue;
        }
        // A global the rest of the binary references: this module holds the
        // one definition, so demoting it lets `globaldce` delete what the
        // other modules resolve against.
        if g.get_name().to_str().is_ok_and(|n| exported.contains(n)) {
            continue;
        }
        if !matches!(g.get_linkage(), Linkage::External) {
            continue;
        }
        g.set_linkage(Linkage::Internal);
    }
}

/// Delete every `declare`-only LLVM function in `module` whose
/// pointer has no remaining uses anywhere in the module. Eager
/// prelude synthesis in `axle_sema` and the unconditional
/// `link_extra_bitcodes` merge both pull external declares the
/// user program never references, so most of the externs in a
/// `--emit llvm -O0` output are dead (popcount32 / leadingZeros32 /
/// the entire ascii / process / random / system facades…).
/// Deleting them keeps the IR readable
/// and shrinks the input the `-O0` emit has to walk.
///
/// Safe at every optimisation level: external defines / used
/// declares are kept (`get_first_use().is_some()`), and the
/// linker still resolves any genuine reference through
/// `libaxle_stdlib.a` / `libaxle_runtime.a` at object link time.
pub(crate) fn prune_dead_externals(module: &Module<'_>) {
    let dead: Vec<inkwell::values::FunctionValue<'_>> = module
        .get_functions()
        .filter(|f| f.count_basic_blocks() == 0)
        .filter(|f| {
            f.as_global_value()
                .as_pointer_value()
                .get_first_use()
                .is_none()
        })
        .collect();
    for f in dead {
        // SAFETY: each `f` has no uses (`get_first_use().is_none()`),
        // so removing it cannot dangle any operand. The collect()
        // above materialises the deletion list before any erasure,
        // so we never invalidate the iterator we are walking.
        unsafe { f.delete() };
    }
}

/// Put every defined function in its own `.text.<name>` section — the
/// manual equivalent of `-ffunction-sections`, which inkwell 0.9 cannot
/// request on the `TargetMachine`. With each function isolated, the ELF
/// linker's `--gc-sections` (passed by the linker driver) drops a
/// function whose whole section is unreferenced, and `--icf` folds
/// identical ones.
///
/// **Functions only, never globals.** Data-sections is deliberately not
/// done: a global may be **thread-local** (`axle_arena_cursor` carries
/// `SHF_TLS`), and naming its section `.data.<name>` keeps the TLS flag
/// while placing it in a `.data.*` section — the linker then merges it
/// into `.data` with incompatible flags (`0x403` vs `0x3`) and the link
/// fails. Functions carry no such per-symbol flag surprise, so the
/// `.text` split is the safe, standard part (rustc emits it by default);
/// the marginal data-sections win is not worth the TLS / comdat hazard.
///
/// **ELF-only**: the pipeline invokes this only for a Linux target,
/// where `--gc-sections` is passed. On COFF (Windows) the linker has no
/// `--gc-sections`, and on Mach-O `-dead_strip` is already
/// subsection-granular — the caller gates on `TargetSpec::is_linux`.
///
/// Skipped: declarations (bodyless functions — they carry no section)
/// and any function that already chose a section (codegen picked it
/// deliberately). The section suffix is the function's own mangled name,
/// already deterministic, so the emitted object stays reproducible.
pub(crate) fn apply_section_partitioning(module: &Module<'_>) {
    for f in module.get_functions() {
        if f.count_basic_blocks() == 0 || f.get_section().is_some() {
            continue;
        }
        if let Ok(name) = f.get_name().to_str() {
            f.set_section(Some(&labels::ll_text_section(name)));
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
///   consequence — and because `@link_name` means the emitted name is not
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
pub(crate) fn link_visible_symbols(hir: &axle_hir::HirProgram, unit: &UnitPlan) -> HashSet<String> {
    let mut names: HashSet<String> = hir
        .functions
        .iter()
        .filter(|f| f.c_export)
        .map(|f| f.link_name.clone().unwrap_or_else(|| f.name.clone()))
        .collect();
    if !unit.is_whole_program() {
        names.extend(
            hir.functions
                .iter()
                .enumerate()
                // Owned only: a replicated body is `internal` in every unit,
                // which this pass leaves alone anyway.
                .filter(|(i, _)| unit.bodies.role(*i) == BodyRole::Owned)
                .map(|(_, f)| f.link_name.clone().unwrap_or_else(|| f.name.clone())),
        );
        names.extend(shared_state::SYMBOLS.iter().map(|s| (*s).to_string()));
    }
    names
}

#[cfg(test)]
mod tests {
    use inkwell::context::Context;

    use super::{apply_section_partitioning, prune_dead_externals};

    /// `prune_dead_externals` deletes exactly the bodyless declares with
    /// no remaining uses: a *used* declare is kept (an operand dangle
    /// would be UB), a defined function is kept, and an *unused* declare
    /// is dropped. Locks the invariant the `unsafe f.delete()` SAFETY
    /// note assumes — prune never touches a live symbol.
    #[test]
    fn test_prune_dead_externals_drops_only_unused_declares() {
        let ctx = Context::create();
        let module = ctx.create_module("prune_probe");
        let void_ty = ctx.void_type();
        let fn_ty = void_ty.fn_type(&[], false);

        // (a) a declare that IS used by a defined caller.
        let used_decl = module.add_function("used_decl", fn_ty, None);
        // (b) a declare with no uses anywhere.
        let _unused_decl = module.add_function("unused_decl", fn_ty, None);
        // (c) a defined function that calls (a).
        let caller = module.add_function("caller", fn_ty, None);
        let builder = ctx.create_builder();
        let entry = ctx.append_basic_block(caller, "entry");
        builder.position_at_end(entry);
        builder
            .build_call(used_decl, &[], "c")
            .expect("call must build");
        builder.build_return(None).expect("ret must build");

        prune_dead_externals(&module);

        assert!(
            module.get_function("used_decl").is_some(),
            "a used declare must survive prune"
        );
        assert!(
            module.get_function("caller").is_some(),
            "a defined function must survive prune"
        );
        assert!(
            module.get_function("unused_decl").is_none(),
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
        use inkwell::values::BasicValue;
        let ctx = Context::create();
        let module = ctx.create_module("sections_probe");
        let void_ty = ctx.void_type();
        let i32_ty = ctx.i32_type();

        // (a) a defined function → `.text.<name>`.
        let defined = module.add_function("myfn", void_ty.fn_type(&[], false), None);
        let bb = ctx.append_basic_block(defined, "entry");
        let builder = ctx.create_builder();
        builder.position_at_end(bb);
        builder.build_return(None).expect("ret must build");

        // (b) a bodyless declare → no section.
        let declare = module.add_function("extern_fn", void_ty.fn_type(&[], false), None);

        // (c) a defined global — must be LEFT ALONE (data-sections is unsafe:
        // a thread-local would land in `.data.*` with a TLS flag conflict).
        let g = module.add_global(i32_ty, None, "myvar");
        g.set_initializer(&i32_ty.const_int(0, false).as_basic_value_enum());

        apply_section_partitioning(&module);

        assert_eq!(
            defined.get_section().and_then(|s| s.to_str().ok()),
            Some(".text.myfn"),
            "a defined function must land in its own .text section"
        );
        assert!(
            declare.get_section().is_none(),
            "a bodyless declare must not get a section"
        );
        assert!(
            g.get_section().is_none(),
            "a global must never be sectioned (TLS flag-conflict hazard)"
        );
        module
            .verify()
            .expect("module must verify after partitioning");
    }

    /// `internalize_post_link` demotes a *defined* `External` global to
    /// `Internal` (so `globaldce` can drop it if dead), while leaving an
    /// `External` **declaration** (no initializer — an extern reference
    /// lld must still resolve) and an already-non-`External` global
    /// untouched. Locks the global-side skip logic the module doc states.
    #[test]
    fn test_internalize_post_link_globals_demotes_defined_skips_extern_and_internal() {
        use std::collections::HashSet;

        use inkwell::module::Linkage;
        use inkwell::values::BasicValue;

        use super::internalize_post_link;

        let ctx = Context::create();
        let module = ctx.create_module("globals_probe");
        let i32_ty = ctx.i32_type();
        let zero = i32_ty.const_int(0, false).as_basic_value_enum();

        // (a) External + initializer → a defined, exported global
        // (a stdlib vtable / RTTI / string-pool shape) → demote to Internal.
        let defined_ext = module.add_global(i32_ty, None, "defined_ext");
        defined_ext.set_initializer(&zero);

        // (b) External + no initializer → an extern declaration → kept.
        let extern_decl = module.add_global(i32_ty, None, "extern_decl");

        // (c) Private + initializer → codegen chose the linkage → kept.
        let private_def = module.add_global(i32_ty, None, "private_def");
        private_def.set_initializer(&zero);
        private_def.set_linkage(Linkage::Private);

        internalize_post_link(&module, &HashSet::new());

        assert!(
            matches!(defined_ext.get_linkage(), Linkage::Internal),
            "a defined External global must be demoted to Internal"
        );
        assert!(
            matches!(extern_decl.get_linkage(), Linkage::External),
            "an External declaration (no initializer) must stay External"
        );
        assert!(
            matches!(private_def.get_linkage(), Linkage::Private),
            "a non-External global must be left as codegen chose it"
        );
        module
            .verify()
            .expect("module must verify after internalize");
    }

    /// A name in the exported set keeps its linkage, and the identical
    /// function without it does not. The pair is the assertion: a test on
    /// the exemption alone would pass over a build that had stopped
    /// internalizing anything at all.
    #[test]
    fn test_internalize_post_link_keeps_an_exported_function_external() {
        use std::collections::HashSet;

        use inkwell::module::Linkage;

        use super::internalize_post_link;

        let ctx = Context::create();
        let module = ctx.create_module("exports");
        let fn_ty = ctx.i32_type().fn_type(&[], false);

        let exported = module.add_function("axle_add", fn_ty, None);
        let ordinary = module.add_function("helper", fn_ty, None);
        for f in [exported, ordinary] {
            let bb = ctx.append_basic_block(f, "entry");
            let b = ctx.create_builder();
            b.position_at_end(bb);
            let _ = b.build_return(Some(&ctx.i32_type().const_zero()));
        }

        let mut names = HashSet::new();
        names.insert("axle_add".to_string());
        internalize_post_link(&module, &names);

        assert!(
            matches!(exported.get_linkage(), Linkage::External),
            "an exported function must stay visible to the linker"
        );
        assert!(
            matches!(ordinary.get_linkage(), Linkage::Internal),
            "and one nobody exported must not"
        );
    }
}
