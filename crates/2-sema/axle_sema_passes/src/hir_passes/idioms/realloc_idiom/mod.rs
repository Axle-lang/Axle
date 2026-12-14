//! Recognising a hand-written `realloc` — an allocation that supersedes a
//! buffer whose contents are copied into it and which is then released. A
//! growable container grows by hand: bind the old buffer, allocate a bigger
//! one, copy the live prefix across, free the old. That is `realloc` spelled
//! out over four statements, and nothing in the HIR says so — each piece reads
//! as an unrelated allocation, loop and free.
//!
//! Entry: `run`, the whole program, a rewriting pass in the analyses schedule
//! after `alloc_routing` and `template_body`. Exit: the allocation stamped with
//! `supersedes`, the copy and the free deleted.
//!
//! The pattern detail lives in `recognise` (the shape) and `places` (the place
//! holding the buffer). A block that allocates an array and releases one is a
//! candidate and files one decision-journal line under its allocation: the fold,
//! or the furthest premise the recognisers reached (`site`, `miss`).
//!
//! # The two spellings of the idiom
//!
//! Stamping the relationship makes the *pair* the fact — this allocation
//! replaces that buffer — because codegen then hands both to `realloc` and the
//! copy disappears rather than merely getting cheaper. Two directions re-point
//! the place, recognised separately because what can observe the old buffer
//! differs:
//!
//! ```text
//! let old = place; place = malloc(n); copy(place <- old); free_array(old)
//! ```
//!
//! Here the allocation itself re-points the place, so the old buffer survives
//! only in `old`; scanning the block for every other mention of that local is
//! then a complete proof that nothing reads it after the rewrite — a local is
//! not reachable from a callee, so a statement that does not name it cannot
//! observe it.
//!
//! ```text
//! let tmp = malloc(n); copy(tmp <- place); free_array(place); place = tmp
//! ```
//!
//! Here the new buffer is bound to a temp and the place is published
//! afterwards, so the old buffer lives in the place itself — which any callee
//! reaching the receiver can read. The span between the allocation and the
//! store is therefore required to be inert, not merely unmentioned.
//!
//! # What the stamp asserts
//!
//! [`HirReallocSource`] carries the buffer being replaced (`old`), the element
//! count the deleted copy preserved (`preserved`) and whether that copy's
//! accesses were proven in bounds or guarded (`copy_bounds: CopyBounds`). A
//! `Proven` copy needs nothing more: `realloc` keeps `min(old, new)` bytes on
//! its own, so the count is the witness for dropping it. A `Checked` copy keeps
//! its guard, as one comparison in front of the `realloc` — a count past either
//! length aborts exactly where the loop would have.
//!
//! The deletion is **conditional on the stamp landing**. Both halves address
//! the same statement, so a mismatch is unreachable — but if it ever became
//! reachable, deleting the copy and the free without recording who refills the
//! buffer is precisely the silent miscompile this pass must never produce.
//! Leaving the statements alone costs the optimisation and nothing else.
//!
//! # Which compilation may rewrite a body
//!
//! A native shim has no body; an async body is a state machine whose statement
//! order no longer matches the source path; an un-instantiated template body
//! answers every gate off `TypeParam` and is never emitted. In a stdlib build
//! the destructive rewrite is admissible only for a body lowered *only* here —
//! [`rewrite::body_stays_in_this_compilation`] admits a method of a concrete class,
//! carried onward as bitcode alone, and refuses a generic class's method, a
//! generic function, a trait method and a free function, some because they
//! travel and the rest because a refusal costs one copy.

mod miss;
mod places;
mod published;
mod recognise;
mod rewrite;
mod site;
#[cfg(test)]
mod tests;

pub(crate) use rewrite::run;
