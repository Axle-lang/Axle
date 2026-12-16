//! Scalar loop-invariant code motion (LICM).
//!
//! Entry: [`run`], every function of the program, in the post-check schedule.
//! Exit: a loop body's top-level `let` of a pure non-trapping value — a pure
//! non-throwing call, or a buried arithmetic sub-expression — lifted into a
//! pre-header before the loop, computed once instead of every iteration.
//!
//! ## What is hoistable
//!
//! A top-level `let x = e` is hoistable only when `x` is a **by-value scalar**
//! (a non-scalar value's drop is already scheduled by `drop_insertion`), `x` is
//! never reassigned, and every operand `e` reads is external
//! (`operands_all_external` — not reassigned, address-taken, body-declared, or
//! the induction).
//!
//! `e` must be one of three surfaces: non-trapping pure arithmetic
//! (`is_hoistable_init`, no `Div` / `Mod` whose divisor could be `0` / `-1`); a
//! read of memory (`is_hoistable_load`: a field read such as `obj.scale`, a
//! length read, a cast — never an `Index` or a `Deref`, which can trap if
//! speculated ahead of a zero-trip loop, and `contains_trapping_load` refuses a
//! subtree holding one anywhere), only when the whole body writes no memory
//! (`body_writes_memory`); or a call proven pure and non-throwing
//! (`is_hoistable_call`: `MemoryEffect::None` in the `purity` snapshot, absent
//! from `may_throw`), under that same veto — the call writes nothing, but the
//! body's writes could still matter to whatever depended on it running in
//! place. A callee whose body may abort (`trap`) is carried like an overflow
//! trap: only where it would have run first anyway.
//!
//! An exact `+ - *` no analysis proved to fit is a trap, so it is hoistable only
//! where the trap would have fired anyway: in the leading statements of a body
//! certain to run once (`first_iteration`: a `do-while`, or a `for-of` over a
//! literal non-empty range) with nothing observable before it. Everywhere else
//! the overflow check stays in the loop.
//!
//! A hoistable sub-expression buried in a still-variant term is extracted on
//! its own ([`SubexprExtractor`]), inside the `trivial_leaf_children_mut`
//! family only — it never crosses a `Call` / `Field` / `Index` / `Match`
//! boundary into a pattern-bound or nested-loop-scoped local it could mistake
//! for external.
//!
//! ## Loops, soundness, ids
//!
//! `for-of` and `while` go through `pull_invariants` (the `for-of` folds its
//! induction in via `add_induction`); `do-while` reuses that path with no
//! pattern.
//!
//! A C-style `for` goes through `pull_for_loop_invariants`, gated on
//! `init` declaring a fresh local — the counter `update` reassigns; `update`
//! lives outside `body.stmts`, so its writes (`add_expr_writes`) and memory
//! stores (`expr_writes_memory`) are folded in by hand, and a `for (; cond; )`
//! has no counter to exclude and is left untouched.
//!
//! [`addr_taken::collect`] is the whole-function aliasing floor, taken before
//! the body is borrowed mutably: once the loop writes memory, every
//! address-taken binding joins the variant set (`poison_address_taken`),
//! because a store through an escaped pointer can change it with no
//! reassignment the dependency scan would see, and Axle has no alias analysis
//! to say otherwise.
//!
//! [`run`] snapshots `HirProgram::purity` and the set of functions whose mask
//! lets something out itself, calling `hir_analyses::purity` / `may_throw`
//! directly, because `run_analyses` — the official phase-3 stamp — runs after
//! this transform; the snapshot never reaches codegen.
//!
//! A sub-expression temporary is minted through [`LocalMinter`], never
//! `max(locals) + 1`: a `for` / `for-of` induction is bound to a phi with no
//! backing `HirLocal`.
//!
//! Descent is [`walk_stmt_rewrite`], bottom-up, and a `let` always precedes its
//! uses, so one top-down sweep settles a whole chain.

mod first_iteration;
mod invariance;
mod load_hoist;
mod pass;
mod rewrite;
#[cfg(test)]
mod tests;
mod trap;

pub(in crate::hir_passes) use pass::run;
