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

mod container;
mod dataflow;
mod domain;
mod fault;
mod graph;
mod interproc;
mod invariant;
mod methods;
mod run;
#[cfg(test)]
mod test_support;
mod trace;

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

/// The write-channel recogniser the shape tests exercise directly. `fault` is
/// private to this module, so the real path is not nameable from `crate::tests`
/// — the tests reach it through this re-export, and only they name it.
#[cfg(test)]
pub(crate) use fault::fault_lower;
#[cfg(test)]
pub(crate) use test_support::{
    call_in_proves_receiver_non_empty, claims_a_field_nonpositive, entry_fact_proves_size_bound,
    proves_size_strict_under_precondition, verified_field_le_field, verified_invariant_edges,
    whole_program_verified,
};
