//! Whole-program facts: the conditional prologues `main` must emit, the
//! interning tables a leaf expression materialises from, the two stamps parked
//! on side tables because their HIR node has no field to hold them, and the
//! whole-program premises a piece of LLVM metadata rests on.
//!
//! Read by `emit_body`'s entry-point prologue, by the literal lowerers, by the
//! unwind edge, and by the metadata attachers.

use axle_hir::{ColdArm, HirGlobal, HirNodeId, HirStmt, Interval};

use crate::hir_codegen::ProgramCodegen;

/// Whether the binary contains a `VectorBuiltin` call, so `main` must resolve
/// the CPU's SIMD level before any user statement runs.
///
/// Stamped by sema's `vector_builtins::make_vec_call`. A `false` that should
/// have been `true` leaves every multi-versioned kernel pointer unset; a
/// needless `true` costs one `cpuid` probe, so the flag fails safe upward.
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
/// Stamped by `hir_analyses::hash_key_usage`, which derives it from the very
/// property the prologue must match. A `false` that should have been `true`
/// leaves every `hash_key` site hashing against the zero seed — the HashDoS
/// hazard `tools/watchdogs/check_hash_seed_before_use.sh` freezes.
pub(in crate::hir_codegen) fn needs_hash_seed(cg: &ProgramCodegen<'_, '_>) -> bool {
    cg.hir.uses_hash_key
}

/// Whether a heap array's `[capacity | length]` header, once written at
/// allocation, is never rewritten at that address — the premise
/// `!invariant.load` asserts to LLVM about a length load
/// (`mem::index::length::load_dynamic_array_len`).
///
/// It stops holding as soon as the program contains one superseding allocation.
/// `hir_passes::realloc_idiom` stamps [`axle_hir::HirReallocSource`] on such an
/// allocation, and codegen then grows the block through `realloc`, which extends
/// it **in place** whenever the allocator can — so the header write rewrites the
/// very word an earlier load already read. Under the metadata LLVM is entitled
/// to hoist that load out of the loop that grows the buffer, or to reuse it past
/// the grow, and the address it then reads is the block `realloc` may have
/// moved.
///
/// The question is asked of the whole program rather than of the buffer,
/// because a length load names an address codegen cannot trace back to the
/// allocation that produced it. Which way that runs: one grow anywhere costs
/// every length load its metadata, and never the reverse — the fact is written
/// by the pass that creates the hazard ([`axle_hir::HirProgram::has_buffer_realloc`]),
/// so a program with no grow keeps the claim it is entitled to.
pub(in crate::hir_codegen) fn array_header_is_write_once(cg: &ProgramCodegen<'_, '_>) -> bool {
    !cg.hir.has_buffer_realloc
}

/// The owned-local scope-exit cleanups sema stamped for a site whose HIR node
/// carries no per-node effect summary — the four allocation variants (their
/// constructor can throw) and the `await` verbs.
///
/// Those node kinds have no field to hold the list, so the stamp lives in
/// `HirProgram::call_site_unwind_cleanups`, keyed by node id. An entry keyed
/// that way does not follow a cloned subtree: `inline_trivial` and generic
/// instantiation renumber what they copy, so a copied allocation or await
/// loses its cleanups and every owned local live in the frame leaks on that
/// unwind edge. A `Call` node reads its own `CallEffect` instead and is immune.
///
/// An absent key yields an empty slice: conservative against a double-free
/// (nothing is released twice) and anti-conservative for a leak.
pub(in crate::hir_codegen) fn unwind_cleanups<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: HirNodeId,
) -> &'hir [HirStmt] {
    match cg.hir.call_site_unwind_cleanups.get(&id) {
        Some(stmts) => stmts,
        None => &[],
    }
}

/// Which arm of an `if` sema proved cold, keyed by the condition's node id.
///
/// Stamped by `hir_analyses::cold_fn`. An absent key is `ColdArm::Neither` —
/// no branch weight, which is the shape LLVM assumes anyway, so a missing
/// stamp costs a layout hint and never correctness.
pub(in crate::hir_codegen) fn cold_if_arm(cg: &ProgramCodegen<'_, '_>, id: HirNodeId) -> ColdArm {
    cg.hir.cold_if_arms.get(&id).copied().unwrap_or_default()
}

/// The largest value sema proved an allocation's element count can take, keyed by
/// the count expression's node id, or `None` when no finite ceiling was proved.
///
/// Read by [`crate::hir_codegen::mem::array_size`] to decide whether the byte-size
/// arithmetic can overflow. The ceiling lives in `HirProgram::nonneg_values`
/// (the interval `range` recorded for that node) rather than on the payload,
/// because the same interval already travels there for the `count >= 0` question
/// and a second copy on the node would be a drift channel between them.
///
/// A `None` — no entry, an unbounded interval, or a ceiling past `u64` — leaves
/// the checked-arithmetic guard in place. So an un-run analysis costs two
/// intrinsics and a branch, never a wrapped product.
pub(in crate::hir_codegen) fn proven_count_ceiling(
    cg: &ProgramCodegen<'_, '_>,
    id: HirNodeId,
) -> Option<u64> {
    let Interval::Range { lo, hi } = cg.hir.nonneg_values.get(&id).copied()? else {
        // ⊥ says the node is unreachable, not that its value is small. Reading it
        // as a ceiling would drop the guard on a claim about no value at all.
        return None;
    };
    // The ceiling is only meaningful alongside the floor: the product is read
    // unsigned, so a negative `lo` would make `hi` say nothing about the value the
    // multiply actually sees.
    if lo < 0 {
        return None;
    }
    u64::try_from(hi).ok()
}

/// `true` when sema proved the value at `id` is non-negative — the floor half of
/// the interval [`proven_count_ceiling`] reads the ceiling from.
///
/// Separate from the ceiling because the two guards they discharge cover each
/// other: the sign compare and the checked byte-size arithmetic must never both
/// fall on one answer.
///
/// Every non-answer is `false`, and each is named rather than grouped: an absent
/// entry means nothing was proven, while `⊥` means the node is *unreachable* —
/// which says nothing about the value a reachable execution would see, so reading
/// it as a bound would discharge a guard on a claim about no value at all.
pub(in crate::hir_codegen) fn count_is_nonneg(cg: &ProgramCodegen<'_, '_>, id: HirNodeId) -> bool {
    match cg.hir.nonneg_values.get(&id) {
        Some(Interval::Range { lo, .. }) => *lo >= 0,
        Some(Interval::Empty) => false,
        None => false,
    }
}

/// The interned bytes behind a `StringId`, or `None` for an id the program
/// does not carry (which a hand-built-HIR or fuzz fixture can ship).
///
/// The borrow is `&'hir`, straight off `HirProgram::strings`, so a caller that
/// needs `&mut cg` afterwards does not have to copy the payload out.
pub(in crate::hir_codegen) fn interned_string<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: u32,
) -> Option<&'hir str> {
    cg.hir.strings.get(id as usize).map(String::as_str)
}

/// The definition of a top-level global, or `None` for an out-of-range id.
///
/// A `const` / `let` global is a compile-time constant: sema stamps the value
/// on the [`HirGlobal`], and the use site materialises it inline rather than
/// reading module-level storage.
pub(in crate::hir_codegen) fn global_const<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: u32,
) -> Option<&'hir HirGlobal> {
    cg.hir.globals.get(id as usize)
}
