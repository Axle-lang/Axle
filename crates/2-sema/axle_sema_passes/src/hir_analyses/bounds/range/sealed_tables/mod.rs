//! Element intervals for array tables nothing but their own name can reach.
//!
//! A local array whose every write is a `t[i] = v` in the function that declares
//! it holds, in every cell, either what its initializer put there or one of those
//! stored values. The join of the two bounds any read of any cell — flow
//! insensitive, so it needs no fixpoint and is indifferent to the order, count or
//! reachability of the stores. `ranges` computes it once per function, before
//! the interpretation starts, and hands it to `RangeCtx`, whose `Index` read
//! transfer consumes it.
//!
//! The pieces: `declared` says which locals are tables and what the initializer
//! wrote, `uses` says which of them are sealed and what their stores hold,
//! `unbound` evaluates a value with every local unknown but the loop counters
//! the store sits inside, and the join with the
//! width discipline is the kernel's `Interval::cell_contents`. A table whose
//! stores read its own cells is bounded, when it can be, by `inductive`: an
//! interval proposed from the body's moduli and kept only if the stores preserve
//! it.
//!
//! Single writer: `element_ranges`, called from the one place a `RangeCtx` is
//! built. The map is part of that context, so it is complete before the first
//! expression is evaluated and read-only after.

mod declared;
mod inductive;
mod ranges;
mod unbound;
mod uses;

pub(super) use ranges::element_ranges;

#[cfg(test)]
mod tests;
