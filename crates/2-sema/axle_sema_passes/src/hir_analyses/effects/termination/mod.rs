//! Per-function termination / forward-progress analysis.
//!
//! Targets `mustprogress`; `will_return` is its callee gate and never LLVM's
//! `willreturn`, which a trap-ending path would violate ([`TerminationInfo`]).
//! Populates [`HirProgram::termination`] with a [`TerminationInfo`] per function so
//! codegen can attach the matching LLVM attribute.
//!
//! Entry: a whole [`HirProgram`] — **whole-program**, not per-function, because a
//! caller returns only if its callees do. Exit: one `TerminationInfo` per non-default
//! user function.
//!
//! The two proofs are one-sided: a `false` only forfeits an optimisation, a `true` is a
//! claim the optimiser may act on destructively. `will_return` requires no loop of any
//! kind and every call reaching a callee already proven to return; `must_progress`
//! admits a proven-bounded counted `for` but admits no call inside a loop — a callee
//! proven to *return* might still not return *promptly*, and a bounded loop calling
//! anything is not the vectorisable shape the attribute serves.
//!
//! The per-function scan ([`walker::TerminationWalker`]) reduces each body to the
//! hazard flags [`LocalTermination`] carries — `has_loop`, `has_unproven_loop`,
//! `call_in_loop`, `has_opaque_call`, and the user `callees`. Every field is a *hazard*,
//! so the all-false default is the optimistic end and a finding only ever removes a
//! proof, the conservative direction for a claim the optimiser acts on destructively.
//! [`loop_class`] decides whether a loop's count is proven, [`counted_for`] proves a
//! C-style `for` bounded — the shared counted-loop shape with this proof's rigour on
//! top — and [`call_edges`] supplies the constructor / destructor lookup.
//!
//! The hazard lives in Axle bodies, so a *least* fixpoint ([`will_return_fixpoint`])
//! over the direct-call graph closes mutual recursion and an acyclic call to a
//! non-returning callee at once: a function enters the proven set only once its body is
//! loop-free and every callee is already in it, so no recursive cycle can enter without
//! an explicit SCC search. The walk records the constructor / destructor edges sema
//! inserts, which carry no `Call` node to see. An unresolved edge is opaque — the
//! conservative direction, denying the proof — while a body-less `extern "C"` C-ABI leaf
//! the compiler ships is seeded as proven, since denying it would forfeit the attribute
//! program-wide without closing a hazard.
//!
//! The admission predicate is monotone in the proven set, so the kernel's
//! iterate-until-stable growth ([`axle_sema_kernel::dataflow::grow_fixpoint`]) converges
//! to a set independent of candidate order. A function's verdict reaches the optimiser
//! as an LLVM attribute only when it is not the [`TerminationInfo::default`] — the safe
//! floor.

mod call_edges;
mod compute;
mod counted_for;
mod loop_class;
mod walker;

#[cfg(test)]
mod tests;

pub(crate) use compute::compute;
