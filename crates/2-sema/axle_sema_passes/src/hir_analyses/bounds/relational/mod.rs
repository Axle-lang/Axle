//! Relational bounds-check elision — stamp `BoundsCheckPolicy::Elided` on an
//! `arr[i]` access whose index a chain of difference relations proves within
//! `[0, len(arr))`, where the per-value `range` pass cannot.
//!
//! Where `range` / `bounds_dom` / `bounds_redundancy` bound an index against
//! *constants*, this pass reasons **between variables**: an outer guard
//! `if (n <= a.length)` and a loop guard `i < n` compose — through the kernel
//! difference-bound domain ([`axle_sema_kernel::relational`]) — to
//! `i < a.length`. It runs after all three, so it only ever upgrades a
//! still-`Checked` access, and codegen reads the stamped `check` at
//! `mem/index/gep.rs` exactly as for `range` (CONV-001).
//!
//! A forward **must** dataflow over a per-function CFG ([`graph`]): each block is a
//! node, an `if` / `while` guard becomes a synthetic assume-node carrying its
//! polarised difference edges, and a write invalidates every relation naming the
//! written binding. The merge operator is *intersection* — a fact survives only
//! when proven on every incoming path — so the analysis is trusted only **when it
//! converges**, and a non-converged solve keeps every guard (sound by omission).
//!
//! Every rule keeps the check when in doubt (an invalidated relation is dropped,
//! an unmodelled statement bails the function), and the pass only ever writes
//! `Elided`: an un-run pass leaves every guard `Checked`.
//!
//! # The folder
//!
//! `run` sequences the phases; `domain` is the vocabulary and the constraint
//! policy; `graph` builds the per-function CFG; `dataflow` solves a unit and reads
//! back what it decided; `invariant` derives, verifies and spends class
//! invariants; `container` closes the capacity tiers those invariants rest on;
//! `interproc` carries the facts that cross a call; `fault` elides a conditional
//! fault; `methods` is the program-wide method-resolution table the phases resolve
//! a call through; `trace` is the env-gated diagnostics aid.
//!
//! Siblings name each other by the real path
//! (`crate::hir_analyses::relational::<folder>::<module>`). The re-exports below
//! are the whole surface reached from *outside* this folder, and each one is
//! there because something outside the folder names it.

#[cfg(test)]
mod constructor_solves_tests;
mod container;
mod dataflow;
mod domain;
mod fault;
mod graph;
mod interproc;
#[cfg(test)]
mod interproc_tests;
mod invariant;
#[cfg(test)]
mod invariant_tests;
pub(crate) mod methods;
mod run;
#[cfg(test)]
mod test_support;
mod trace;
#[cfg(test)]
mod whole_program_tests;
#[cfg(test)]
mod write_shape_tests;

/// The name every decision this pass records carries in the decision journal —
/// the identity a reader groups the `--emit=decisions` output by, and the one the
/// schedule registers the pass under.
pub(crate) const PASS_NAME: &str = "relational";

/// Conditional-fault elision — retarget a `recv.f(i) ?? d` whose fault the
/// relational proof discharges to `f`'s happy-path access. Runs after the
/// relational pass itself.
pub(crate) use fault::fault_lower::run as elide_conditional_faults;
/// The condition node of a function's leading fault-guard clause — the one
/// question `hir_analyses::cold_fn` asks of this module's recognition.
pub(crate) use fault::fault_summary::leading_fault_guard;
/// Recognises each container-accessor shape once and stamps it on the function.
pub(crate) use interproc::accessor_stamp::stamp as stamp_accessor_shapes;
/// The pass entry point: sequences the phases over the whole program and
/// stamps `Elided` on every access it proves in bounds.
pub(crate) use run::run;

/// The per-local non-negativity witness — the literal seeds, and a loop
/// counter's `i = i + 1` self-induction no interval domain can state.
///
/// Re-exported because every consumer of "is this local `>= 0`" reads it: the
/// accessor-coalesce folder, `loop_bounds_hoist`'s exactness marks and the
/// `strength_reduce` transform. Each names the [`NonnegPremise`] it rests on:
/// the bounds elisions accept the self-induction's bounded-execution policy,
/// and the two that change what the program computes on a negative value (a
/// logical shift for a division, a no-wrap flag on an add) do not.
pub(crate) use dataflow::nonneg::{proven_nonneg_locals, NonnegPremise};

/// The conditional-fault elision reached from the accessor-coalesce folder
/// beside this one: its `shape`/`rewrite` read the guard a bounded read faults
/// under and the substitution that opens the read into the callee's own check.
pub(crate) use fault::fault_lower;
/// The per-function relational fault guards the accessor-coalesce folder reads
/// to re-check a stamped accessor against the summary it was recognised from.
pub(crate) use fault::fault_summary;
/// The sealed-callee gate, re-exported for the suite that drives it directly;
/// production reaches the module by its full path under `interproc`.
#[cfg(test)]
pub(crate) use interproc::sealed_callees;

/// The vocabulary a suite states an invariant edge and reads its verdict in.
#[cfg(test)]
pub(crate) use domain::terms::Term;
#[cfg(test)]
pub(crate) use invariant::invariant_solve::ExitVerdict;

/// The fixtures the relational suites drive directly; `test_support` is
/// private to this module otherwise.
#[cfg(test)]
pub(crate) use test_support::{
    call_in_proves_receiver_non_empty, claims_a_field_nonpositive, constructor_field_relations,
    constructor_verdicts, entry_fact_proves_size_bound, proves_size_strict_under_precondition,
    verified_class_edges, verified_field_le_field, verified_invariant_edges,
    whole_program_verified,
};
