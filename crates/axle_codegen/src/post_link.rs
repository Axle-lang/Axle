//! Post-link cleanup passes — run after
//! `Compiler::link_extra_bitcodes` folds `stdlib.bc` in, before
//! LLVM's `default<OX>` pipeline.

use inkwell::module::{Linkage, Module};
use inkwell::values::BasicValue;

/// Demote every defined function except `main` from
/// `Linkage::External` to `Linkage::Internal`. With the stdlib
/// bitcode just folded in via `link_in_module`, the pre-
/// monomorphised stdlib bodies (HashMap × 12 instantiations, every
/// prelude facade) would otherwise stay live at the link boundary
/// — `globaldce` won't drop `External` defs. After this pass it
/// can delete the ones the user never reaches.
///
/// Skips `declare`-only functions (`count_basic_blocks == 0`) —
/// those are externs to `axle_runtime` / libc that need their
/// linkage preserved for the eventual lld step. Also skips
/// anything still carrying non-`External` linkage (codegen
/// already chose `Internal` / `Private` / `LinkOnce`
/// deliberately — e.g. `@axle_hash_seed` or per-fn helper
/// thunks). Safe because the final lld step links one Axle
/// module into one executable; no other TU references these
/// symbols at link time.
pub(crate) fn internalize_post_link(module: &Module<'_>) {
    for f in module.get_functions() {
        if f.count_basic_blocks() == 0 {
            continue;
        }
        if f.get_name().to_str() == Ok(axle_common::abi::fn_name::MAIN) {
            continue;
        }
        if !matches!(f.get_linkage(), Linkage::External) {
            continue;
        }
        f.set_linkage(Linkage::Internal);
    }
}

/// Delete every `declare`-only LLVM function in `module` whose
/// pointer has no remaining uses anywhere in the module. Eager
/// prelude synthesis in `axle_sema` and the unconditional
/// `link_extra_bitcodes` merge both pull external declares the
/// user program never references; without this pass roughly 70 %
/// of the externs in a typical `--emit llvm -O0` output are dead
/// (popcount32 / leadingZeros32 / the entire ascii / process /
/// random / system facades…). Deleting them keeps the IR readable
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

/// Put every defined function and named global in its own per-symbol
/// section (`.text.<name>` / `.rodata.<name>` / `.data.<name>`) — the
/// manual equivalent of `-ffunction-sections` / `-fdata-sections`, which
/// inkwell 0.9 cannot request on the `TargetMachine`. With each symbol
/// isolated, the ELF linker's `--gc-sections` (passed by the linker
/// driver) drops a symbol whose whole section is unreferenced, and
/// `--icf` folds identical sections.
///
/// **ELF-only**: the pipeline invokes this only for a Linux target,
/// where `--gc-sections` is passed. On COFF (Windows) the linker has no
/// `--gc-sections`, and on Mach-O `-dead_strip` is already
/// subsection-granular, so partitioning there would only perturb section
/// naming for no gain — the caller gates on `TargetSpec::is_linux`.
///
/// Skipped: declarations (bodyless functions, uninitialised globals) —
/// they carry no section; any symbol that already chose a section
/// (codegen picked it deliberately); and anonymous globals (no name to
/// key a section on). The section suffix is the symbol's own mangled
/// name, already deterministic, so the emitted object stays reproducible.
pub(crate) fn apply_section_partitioning(module: &Module<'_>) {
    for f in module.get_functions() {
        if f.count_basic_blocks() == 0 || f.get_section().is_some() {
            continue;
        }
        if let Ok(name) = f.get_name().to_str() {
            f.set_section(Some(&crate::labels::ll_text_section(name)));
        }
    }
    for g in module.get_globals() {
        if g.get_initializer().is_none() || g.get_section().is_some() {
            continue;
        }
        let Ok(name) = g.get_name().to_str() else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let section = if g.is_constant() {
            crate::labels::ll_rodata_section(name)
        } else {
            crate::labels::ll_data_section(name)
        };
        g.set_section(Some(&section));
    }
}

#[cfg(test)]
mod tests {
    use super::{apply_section_partitioning, prune_dead_externals};
    use inkwell::context::Context;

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

    /// `apply_section_partitioning` names the section of every *defined*
    /// symbol after its own name (`.text.` / `.rodata.` / `.data.`) and
    /// leaves a bodyless declare untouched — the layout `--gc-sections`
    /// needs. Host-independent: it only sets a string attribute, so it
    /// validates the mechanism on any platform (the pipeline gates the
    /// call on an ELF target).
    #[test]
    fn test_apply_section_partitioning_names_defined_symbols() {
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

        // (c) a defined constant global → `.rodata.<name>`.
        let ro = module.add_global(i32_ty, None, "myconst");
        ro.set_initializer(&i32_ty.const_int(7, false));
        ro.set_constant(true);

        // (d) a defined mutable global → `.data.<name>`.
        let rw = module.add_global(i32_ty, None, "myvar");
        rw.set_initializer(&i32_ty.const_int(0, false));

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
        assert_eq!(
            ro.get_section().and_then(|s| s.to_str().ok()),
            Some(".rodata.myconst"),
            "a defined constant must land in its own .rodata section"
        );
        assert_eq!(
            rw.get_section().and_then(|s| s.to_str().ok()),
            Some(".data.myvar"),
            "a defined mutable global must land in its own .data section"
        );
        module
            .verify()
            .expect("module must verify after partitioning");
    }
}
