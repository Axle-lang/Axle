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
/// random / system facades…). Deleting them now keeps the IR
/// readable and shrinks the input the legacy-codegen `-O0` emit
/// has to walk.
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
