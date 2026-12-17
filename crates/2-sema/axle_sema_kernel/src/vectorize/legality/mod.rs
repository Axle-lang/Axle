//! Every reason a loop stays scalar. `check` is the entry and holds the
//! per-node reasons; `statements` is the statement half, including the
//! dependence rule, with `loads` (what a statement reads) and `interleave` (the
//! rule for a record read at a stride) as its two parts; `mask` says which
//! nodes hold a mask and where a mask may be read.
//!
//! Entry: a loop description and the target. Exit: the facts the plan is built
//! from, or the one refusal that keeps the loop scalar.

pub(in crate::vectorize) mod check;
mod interleave;
pub(in crate::vectorize) mod loads;
pub(in crate::vectorize) mod mask;
mod statements;
