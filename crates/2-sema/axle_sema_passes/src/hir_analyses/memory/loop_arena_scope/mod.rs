//! Per-loop arena scope analysis — detect loop bodies whose arena
//! allocations are provably confined to one iteration and stamp
//! `meta.arena_per_iteration = true` on the loop payload. Codegen reads
//! the flag, takes an inlined mark at the body's entry and rewinds to it on
//! every exit edge of the body (`axle_arena_reset_to_mark` only when the scope
//! spilled into a new chunk), so the arena's peak footprint stays bounded by
//! one iteration's allocations.
//!
//! # Conservative qualification rule
//!
//! A loop body qualifies when **all** of the following hold :
//!
//! 1. The body bumps arena storage at least once — an `ArenaAlloc`, or a
//!    `new T[n]` routed `ArenaBump` — at any depth, nested loops included
//!    (otherwise the flag is meaningless and the codegen wrap would be
//!    wasted IR).
//! 2. No **arena value** is :
//!    - the rhs of an assignment whose lvalue is not a local declared in
//!      the body (an outer local, a parameter, a field, an element, a
//!      deref would smuggle the ref past the reset),
//!    - the value of a `return` or a `throw`,
//!    - an argument at a call position that does not **lend** it
//!      (`OwnershipFacts::lends_arg`): the callee keeps it (`own`, parked,
//!      `async`, moved into a container, unresolved, a trait slot one
//!      implementer of which keeps it), or the call's value is not a
//!      number, `bool`, `char` or `void` and so may name it,
//!    - a launch operand, a coroutine-frame argument, or readable from an
//!      `async` block (each runs past the iteration),
//!    - embedded in an aggregate / behind `&` / laundered through a cast.
//!
//!    An "arena value" is detected by **origin**, not by the `ArenaRef`
//!    type: auto-promotion (`escape::arena::promote`) rewrites
//!    `HeapAlloc`→`ArenaAlloc` but keeps the original `.ty = HeapOwned<T>`
//!    annotation, so a type-only test is blind to every auto-promoted
//!    arena value — the dominant case. A value is arena when it flows from
//!    an arena allocation (directly, through a `Cast` / `Local` / `Field` /
//!    `Index` / `Deref` / `AddrOf` chain, or through a reassigned local),
//!    or carries the explicit `HirType::ArenaRef` type. A number, a `bool`
//!    or a `char` is never one: it names no storage.
//!
//! Bodies that fail the rule keep `meta.arena_per_iteration = false`: the
//! function-exit rewind still bounds total RSS, just not per-iteration.
//!
//! # Why an exit and a nested loop do not disqualify by themselves
//!
//! A `return` or `throw` leaves through the function's exit chain (the
//! cleanup steps codegen runs on every clean and unwinding exit), which runs
//! every finalizer registered
//! since the frame's mark and rewinds to it. That mark lies below every
//! iteration mark, so the exit reclaims the iteration's storage on its own;
//! the per-iteration rewind it skips owes nothing more. A `throw` caught by a
//! `try` outside the loop skips both until the enclosing scope rewinds — the
//! same window a throwing call already opens — and a later mark is taken
//! above the abandoned storage, so no rewind recycles it early.
//!
//! A nested loop's iterations all run inside one iteration of this loop, so
//! its mark lies above this loop's: its own rewind reclaims only what it
//! bumped, and whatever it keeps (it may not qualify) is reclaimed by this
//! loop's rewind. The walk descends into it with this body's locals as the
//! safe targets, so an inner value reaching an outer place disqualifies here.
//!
//! Every loop form is stamped by the same rule — `while`, `do-while`,
//! `for`, and `for-of` over a `Range`. The last lowers outside
//! `HirLoopBuilder` (`loops::range::for_of_range` builds its own
//! induction phi) but honours the flag identically.
//!
//! The rule is intentionally conservative: skipping a legitimate
//! per-iter candidate costs one iteration's worth of arena footprint,
//! whereas mis-firing on an escaping ref is a use-after-free.
//!
//! # One question, two readers
//!
//! [`IterationArena::read`] is the rule, and [`walk_iteration_scopes`] the
//! descent that reaches the loops it is asked of. [`IterationArena::of`] is
//! the same walk with the evidence dropped, the shortcut `hir_passes::escape`
//! takes when it reads a body earlier, under [`ArenaStorage::Placeable`], to
//! decide whether a `new T[n]` declared in the body may be bumped in the arena.
//! This pass reads the body under [`ArenaStorage::Placed`] and stamps the
//! rewind. The early reading confines a buffer only when it says the iteration
//! keeps its arena storage, and it refuses every body the late one refuses, so
//! the loop holding such a buffer is one this pass stamps.
//!
//! # The journal
//!
//! The stamping reading goes through [`IterationArena::read`], which keeps the
//! first arena allocation and the first escape with the route it took
//! ([`route::EscapeRoute`]); the stamp is written from the verdict and the
//! journal line ([`journal`]) from the same reading. A loop that bumps nothing
//! files nothing.

mod checker;
mod journal;
mod origin;
mod route;
mod run;
mod scopes;
mod verdict;

#[cfg(test)]
mod journal_tests;
#[cfg(test)]
mod lending_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod verdict_tests;

pub(crate) use origin::ArenaStorage;
pub(crate) use run::compute;
pub(crate) use scopes::{walk_iteration_scopes, IterationScopes};
pub(crate) use verdict::IterationArena;

/// The schedule label the pass and its journal lines carry.
pub(crate) const PASS_NAME: &str = "loop_arena_scope";
