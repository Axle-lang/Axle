//! Whole-program facts: the conditional prologues `main` must emit, the
//! interning tables a leaf expression materialises from, the stamps parked on
//! side tables keyed by node id.
//!
//! Read by `emit_body`'s entry-point prologue, by the literal lowerers and by the
//! unwind edge.

use axle_hir_core::ids::{GlobalId, HirNodeId, StringId};
use axle_hir_core::verdict::{BranchPredictability, ColdArm};

use axle_hir::program::HirGlobal;

use crate::ProgramCodegen;

/// Whether the binary holds vector code (a `VectorBuiltin` call or a CPU-level
/// copy switch), so `main` must resolve the CPU's SIMD level before any user
/// statement runs.
///
/// Stamped by sema's `vector_builtins::make_vec_call` and by
/// `hir_passes::simd_multiversion`. A wrong `false` leaves every
/// multi-versioned kernel pointer and the level byte unset; a needless `true`
/// costs one `cpuid` probe, so the flag errs towards `true`.
pub(crate) fn needs_simd_init(cg: &ProgramCodegen<'_, '_>) -> bool {
    cg.hir.uses_simd
}

/// Whether the program contains a `try` / `catch` / `throw`, so `main` must
/// populate the runtime's exception-class registry.
///
/// Without one, `axle_native_throw` walks straight to
/// `axle_unhandled_exception` and never consults the registry, so the
/// per-class registration calls would be dead prologue.
pub(crate) fn needs_class_registry(cg: &ProgramCodegen<'_, '_>) -> bool {
    cg.hir.uses_exceptions
}

/// Whether a `hash_key` builtin survives in the final HIR, so `main` must
/// store the hash seed before any load of it.
///
/// Stamped by `hir_analyses::hash_key_usage` from the very property the prologue
/// must match. A wrong `false` leaves every `hash_key` site hashing against the
/// zero seed, the HashDoS hazard `tools/watchdogs/check_hash_seed_before_use.sh`
/// guards.
pub(crate) fn needs_hash_seed(cg: &ProgramCodegen<'_, '_>) -> bool {
    cg.hir.uses_hash_key
}

/// Whether a function of the final HIR allocates in the arena, so `main` must
/// hand the runtime the four operations that move this program's arena globals in
/// and out of the context that owns them. Sema's
/// [`axle_hir::program::HirProgram::uses_arena`] says which way a wrong answer fails.
pub(crate) fn needs_arena_ops(cg: &ProgramCodegen<'_, '_>) -> bool {
    cg.hir.uses_arena
}

/// Which arm of an `if` sema proved cold, keyed by the condition's node id.
///
/// Stamped by `hir_analyses::cold_fn`. An absent key is [`ColdArm::Neither`]
/// (no branch weight), so a missing stamp costs a layout hint, never
/// correctness.
pub(crate) fn cold_if_arm(cg: &ProgramCodegen<'_, '_>, id: HirNodeId) -> ColdArm {
    cg.hir.cold_if_arms.get(&id).copied().unwrap_or_default()
}

/// Whether sema judged the branch on condition `id` data-dependent, keyed by the
/// condition's node id.
///
/// Stamped by `hir_analyses::loops::unpredictable_branch`. An absent key is
/// `Unknown` (no `!unpredictable`), so a missing stamp costs a conditional move
/// LLVM might have chosen, never correctness.
pub(crate) fn branch_predictability(
    cg: &ProgramCodegen<'_, '_>,
    id: HirNodeId,
) -> BranchPredictability {
    cg.hir.branch_predictability(id)
}

/// The interned string behind a `StringId`, or `None` for an id the program does
/// not carry (a hand-built-HIR or fuzz fixture can ship one). The `&'hir` borrow
/// lets a caller needing `&mut cg` afterwards skip copying the payload.
pub(crate) fn interned_string<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: StringId,
) -> Option<&'hir str> {
    cg.hir.strings.get(id.0 as usize).map(String::as_str)
}

/// The definition of a top-level global, or `None` for an out-of-range id.
///
/// A `const` / `let` global is a compile-time constant: sema stamps the value on
/// the [`HirGlobal`] and the use site materialises it inline instead of reading
/// module storage.
pub(crate) fn global_const<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: GlobalId,
) -> Option<&'hir HirGlobal> {
    cg.hir.globals.get(id.0 as usize)
}

#[cfg(test)]
#[path = "program_tests.rs"]
mod tests;
