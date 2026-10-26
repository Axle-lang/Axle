//! Whole-program facts: the conditional prologues `main` must emit, the
//! interning tables a leaf expression materialises from, the stamps parked on
//! side tables keyed by node id, and the whole-program premises a piece of LLVM
//! metadata rests on.
//!
//! Read by `emit_body`'s entry-point prologue, by the literal lowerers, by the
//! unwind edge, and by the metadata attachers.

use axle_hir::stmt::BranchPredictability;
use axle_hir::{ColdArm, HirGlobal, HirNodeId, Interval};

use crate::hir_codegen::ProgramCodegen;

/// Whether the binary contains a `VectorBuiltin` call, so `main` must resolve
/// the CPU's SIMD level before any user statement runs.
///
/// Stamped by sema's `vector_builtins::make_vec_call`. A wrong `false` leaves
/// every multi-versioned kernel pointer unset; a needless `true` costs one
/// `cpuid` probe, so the flag errs towards `true`.
pub(in crate::hir_codegen) fn needs_simd_init(cg: &ProgramCodegen<'_, '_>) -> bool {
    cg.hir.uses_simd
}

/// Whether the program contains a `try` / `catch` / `throw`, so `main` must
/// populate the runtime's exception-class registry.
///
/// Without one, `axle_native_throw` walks straight to
/// `axle_unhandled_exception` and never consults the registry, so the
/// per-class registration calls would be dead prologue.
pub(in crate::hir_codegen) fn needs_class_registry(cg: &ProgramCodegen<'_, '_>) -> bool {
    cg.hir.uses_exceptions
}

/// Whether a `hash_key` builtin survives in the final HIR, so `main` must
/// store the hash seed before any load of it.
///
/// Stamped by `hir_analyses::hash_key_usage` from the very property the prologue
/// must match. A wrong `false` leaves every `hash_key` site hashing against the
/// zero seed, the HashDoS hazard `tools/watchdogs/check_hash_seed_before_use.sh`
/// guards.
pub(in crate::hir_codegen) fn needs_hash_seed(cg: &ProgramCodegen<'_, '_>) -> bool {
    cg.hir.uses_hash_key
}

/// Whether a function of the final HIR allocates in the arena, so `main` must
/// hand the runtime the four operations that move this program's arena globals in
/// and out of the context that owns them. Sema's
/// [`axle_hir::HirProgram::uses_arena`] says which way a wrong answer fails.
pub(in crate::hir_codegen) fn needs_arena_ops(cg: &ProgramCodegen<'_, '_>) -> bool {
    cg.hir.uses_arena
}

/// Whether a heap array's `[capacity | length]` header, once written, is never
/// rewritten at that address: the premise `!invariant.load` asserts about a
/// length load (`mem::index::length::load_dynamic_array_len`).
///
/// One superseding allocation breaks it: `hir_passes::idioms::realloc_idiom`
/// stamps [`axle_hir::HirReallocSource`] and codegen grows the block through
/// `realloc`, which extends **in place** when it can, so the header write
/// rewrites a word an earlier load already read and LLVM may have reused. Asked
/// of the whole program because a length load names an address codegen cannot
/// trace to its allocation; one grow anywhere costs every length load its
/// metadata ([`axle_hir::HirProgram::has_buffer_realloc`]).
pub(in crate::hir_codegen) fn array_header_is_write_once(cg: &ProgramCodegen<'_, '_>) -> bool {
    !cg.hir.has_buffer_realloc
}

/// Which arm of an `if` sema proved cold, keyed by the condition's node id.
///
/// Stamped by `hir_analyses::cold_fn`. An absent key is `ColdArm::Neither` (no
/// branch weight), so a missing stamp costs a layout hint, never correctness.
pub(in crate::hir_codegen) fn cold_if_arm(cg: &ProgramCodegen<'_, '_>, id: HirNodeId) -> ColdArm {
    cg.hir.cold_if_arms.get(&id).copied().unwrap_or_default()
}

/// Whether sema judged the branch on condition `id` data-dependent, keyed by the
/// condition's node id.
///
/// Stamped by `hir_analyses::loops::unpredictable_branch`. An absent key is
/// `Unknown` (no `!unpredictable`), so a missing stamp costs a conditional move
/// LLVM might have chosen, never correctness.
pub(in crate::hir_codegen) fn branch_predictability(
    cg: &ProgramCodegen<'_, '_>,
    id: HirNodeId,
) -> BranchPredictability {
    cg.hir.branch_predictability(id)
}

/// The largest value sema proved an allocation's element count can take, keyed
/// by the count expression's node id, or `None` when no finite ceiling was
/// proved. Read by [`crate::hir_codegen::mem::array_size`] to decide whether the
/// byte-size arithmetic can overflow.
///
/// The ceiling is the upper end of the interval in `HirProgram::nonneg_values`,
/// the entry that also answers `count >= 0`, so the two cannot drift. `None` (no
/// entry, unbounded, `⊥`, or past `u64`) keeps the checked-arithmetic guard,
/// costing two intrinsics and a branch, never a wrapped product. `⊥` says the
/// node is unreachable, so reading it as a ceiling would drop the guard on a
/// claim about no value at all.
pub(in crate::hir_codegen) fn proven_count_ceiling(
    cg: &ProgramCodegen<'_, '_>,
    id: HirNodeId,
) -> Option<u64> {
    let Interval::Range { lo, hi } = cg.hir.nonneg_values.get(&id).copied()? else {
        // `⊥`; `?` already took the absent entry.
        return None;
    };
    // The multiply reads its operand unsigned, so a negative `lo` makes `hi`
    // say nothing about the value it sees.
    if lo < 0 {
        return None;
    }
    u64::try_from(hi).ok()
}

/// Whether sema proved the value at `id` non-negative, the floor half of the
/// interval [`proven_count_ceiling`] reads the ceiling from. Kept separate
/// because the guards they discharge cover each other: the sign compare and the
/// checked byte-size arithmetic must never both fall on one answer. Every
/// non-answer is `false`; the arms stay named because an absent entry (nothing
/// proven) and `⊥` (unreachable) are different claims.
pub(in crate::hir_codegen) fn count_is_nonneg(cg: &ProgramCodegen<'_, '_>, id: HirNodeId) -> bool {
    match cg.hir.nonneg_values.get(&id) {
        Some(Interval::Range { lo, .. }) => *lo >= 0,
        Some(Interval::Empty) => false,
        None => false,
    }
}

/// The interned string behind a `StringId`, or `None` for an id the program does
/// not carry (a hand-built-HIR or fuzz fixture can ship one). The `&'hir` borrow
/// lets a caller needing `&mut cg` afterwards skip copying the payload.
pub(in crate::hir_codegen) fn interned_string<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: u32,
) -> Option<&'hir str> {
    cg.hir.strings.get(id as usize).map(String::as_str)
}

/// The definition of a top-level global, or `None` for an out-of-range id.
///
/// A `const` / `let` global is a compile-time constant: sema stamps the value on
/// the [`HirGlobal`] and the use site materialises it inline instead of reading
/// module storage.
pub(in crate::hir_codegen) fn global_const<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: u32,
) -> Option<&'hir HirGlobal> {
    cg.hir.globals.get(id as usize)
}
