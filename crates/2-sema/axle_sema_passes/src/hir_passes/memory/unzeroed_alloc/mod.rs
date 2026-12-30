//! Drop the zero-fill from `let arr = T[N];` and `let arr = new T[n];` when sema
//! proves a following fill overwrites every element: setting `fill_elision` on
//! the `ArrayRepeat` lets codegen short-circuit `calloc` to plain `malloc`, and
//! stamping `DataInit::Unzeroed` on the `NewArray` drops its clearing pass
//! (or, on the huge tier, picks the allocation that promises no zeros), so the
//! whole buffer's write bandwidth is not paid twice.
//!
//! The match is narrow — a scalar fill loop whose range is the buffer's own
//! count (a literal, or a local or parameter nothing writes in between), an
//! unaliased buffer, a store at the loop body's top level, no nested
//! conditional — and anything outside it falls through. Each clause is a way
//! the proof could fail: a range that skips an index leaves an element
//! uninitialised, an aliased buffer may be read through the alias before the
//! fill completes, a store under a condition may not run on every iteration,
//! and a count that changed after the allocation makes the loop cover a
//! different number of slots than the buffer holds.
//!
//! The stored value is a read-only expression that never reads the buffer and
//! whose every call is a direct call to a function that declares no exception
//! and is not a coroutine ([`quiet_callees`]). A call that raises mid-fill would
//! leave the tail of the buffer raw for a `catch` to read; a trap aborts the
//! process and observes nothing. A method, trait dispatch, builtin, indirect or
//! imported callee names no single body to ask, so it keeps the zero-fill.
//!
//! A two-level nest `for (o of 0..A) { for (n of 0..B) { buf[o * B + n] = … } }`
//! over `A * B` elements is matched too ([`nest`]): the index is a bijection
//! onto the buffer, and the same body clauses hold for both levels.
//!
//! A bulk copy over the buffer's whole range is a fill too ([`bulk_copy`]):
//! `array_idioms` runs first and leaves no loop to match.
//!
//! A `new T[n]` of owning elements is never matched: the store into a slot
//! nobody wrote would release a garbage previous occupant.
//!
//! A correctness pass first and a perf pass second: one false positive exposes
//! uninitialised memory to the program.
//!
//! Submodules, one question each:
//!
//! | Module | Question |
//! |---|---|
//! | [`target`] | which declaration is a buffer a fill could replace the zeroing of |
//! | [`store`] | the `buffer[index] = value` shape every fill reads |
//! | [`single_loop`] | the one-level fill, by a `for` or a counted `while` |
//! | [`nest`] | the two-level fill over a row-major index |
//! | [`bulk_copy`] | the fill a copy loop became |
//! | [`local_uses`] | whether a statement touches or diverts around the buffer |
//! | [`quiet_callees`] | which callees a stored value may call |
//! | [`scan`] | the pass: find the declaration, find its fill, stamp it |
//!
//! `fill_elision` and `data_init` are stamps the allocator reads, written through
//! `HirStmt::set_declared_array_unwritten` by this pass (and, for `fill_elision`,
//! by the calloc elision of `array_idioms`), so codegen never re-derives the
//! zero-fill decision.
//!
//! Dropping the fill also drops the zeroing the allocator otherwise provides,
//! so the proof must be exact: every element written before any read, on every
//! path the loop can take.

mod bulk_copy;
mod local_uses;
mod nest;
mod quiet_callees;
mod scan;
mod single_loop;
mod store;
mod target;

#[cfg(test)]
mod tests;

pub(in crate::hir_passes) use scan::run;
