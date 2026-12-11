//! Acquisition of a `string` by whoever takes it, decided at the **site**.
//!
//! Two holders release a buffer with themselves and so must be its only owner:
//! a container slot and an exception's `message`. Neither can ask the question
//! from its own side — the *callee* cannot see whether the caller's source was
//! aliased — so this pass answers it where the answer lives, at every site that
//! hands a `string` to one.
//!
//! - A call proven to transfer an owned `string`, a concatenation, a literal
//!   and a name that is provably dying are handed over bare.
//! - Anything else — a name, a place read, an unresolvable call — gets a
//!   `__string_clone`, so `m.put(I64::toString(i), v)` allocates once where a
//!   callee-side copy allocated twice.
//!
//! The two halves:
//! - `container` — the arguments of a consuming container mutator;
//! - `exception` — the stores into an exception's `message`, and the views of
//!   one that leave the handler (`views` decides which values are views, a
//!   `string | null` binding and a `?.` read included);
//! - `owned_arrays` — a `string` element returned out of an array the frame
//!   owns, which leaves as a copy so the array can be released.
//!
//! # Which way it errs
//!
//! Conservative towards the **copy**, hence towards a leak. Only a positively
//! recognised producer is handed over; every other shape, a later HIR variant
//! included, is cloned. A callee the pass cannot resolve is read as keeping its
//! arguments (`retains_arg` answers `true`), so a view passed to it is copied.
//! The opposite error — handing over a surviving source — would let the holder
//! free a buffer someone else holds.
//!
//! Entry: before `materialize_temps`, whose hoist would make a producer and a
//! surviving name both look like a `Local` and erase the distinction.

mod container;
mod driver;
mod exception;
mod owned_arrays;
mod rewriter;
#[cfg(test)]
mod tests;
mod views;

pub(crate) use driver::run;
