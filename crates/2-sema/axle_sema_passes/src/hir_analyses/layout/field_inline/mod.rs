//! Owned-child inlining — which class-typed fields can be stored *in* their parent
//! instead of behind a pointer to a separate allocation.
//!
//! Entry: a whole [`HirProgram`], after `rtti_layout` has settled which classes are
//! polymorphic. Exit: [`HirProgram::inline_fields`], read by codegen when it lays a
//! class out and when it addresses one of its fields.
//!
//! An Axle class is a reference type, so `class Pair { a : Wrap; b : Wrap; }` is three
//! allocations and two indirections. When the children live and die with the parent —
//! what an `own` field *means* — that buys nothing and costs a dependent load on every
//! `p.a.value` a fixed offset would answer; inlining makes
//! `%T.Pair = { %T.Wrap, %T.Wrap }`.
//!
//! The analysis decides **eligibility** and nothing else: the set of `(class, field)`
//! pairs — a [`FieldSlot`](axle_hir_core::verdict::FieldSlot) — whose child provably never outlives, and is never observed
//! apart from, its parent. The layout change reads that set; keeping them apart makes
//! the decision reviewable on its own — an eligibility bug is a use-after-free, and it
//! should not have to be read through a layout diff to be seen.
//!
//! Idempotent over an unchanged program. An `is_stdlib_build` returns early: a stdlib
//! build bakes its layouts into `stdlib.bc` and a user unit must reproduce them
//! exactly, so neither side inlines into a stdlib class.
//!
//! ## The gate
//!
//! [`gate`] holds the clauses, each stated as a reason to **refuse** — the safe
//! direction, since a field left alone costs an allocation where a field wrongly
//! inlined is a dangling pointer — and [`scan`] the observation they are checked
//! against. A field survives only with both halves: written with a fresh child the scan
//! sees (`observed.initialised`), and never disqualified (`observed.disqualified`) —
//! neither implies the other.
//!
//! The clauses refuse:
//!
//! - a `Shared<T>` / `Weak<T>` field — a co-owner's handle would point into a parent it
//!   does not own;
//! - a child whose `ClassFacts::rtti` is `Tagless`, addressable as a base whose layout
//!   the parent does not have;
//! - a field with a stdlib / throwable / `async` frame / `extern "C"` type on either
//!   side — the four frozen ABIs (`stdlib.bc`, `ExceptionPayload`, the coroutine frame,
//!   the C layout);
//! - a field whose class is in a hierarchy — a flattened layout shared with another
//!   class, and a base-typed field holding a subclass;
//! - a write that does not give it a fresh allocation — a value somebody else may hold;
//! - a child with a destructor — an overwrite skipping a teardown the pointer field
//!   performed;
//! - a read that is not *through* or *lent* (`return p.a`, `q.x = p.a`, `&p.a`, `p?.a`,
//!   `let w = p.a`), except `drop self.f` inside `C::__dtor` where `C` declares `f`:
//!   the release is the operation inlining deletes, and nothing broader, because a
//!   user-written `drop()` can hand the child anywhere;
//! - a field whose edge lies on a type cycle — a class containing itself by value has
//!   unbounded size.
//!
//! `gate::drop_cycles` removes **one edge at a time**, rebuilding the graph after each
//! removal rather than dropping every field whose class lies on a cycle: breaking a
//! cycle leaves its remaining edges legitimate, and "the class is on a cycle" is coarser
//! than "this field's edge is on a cycle". The chosen set is sorted before the filter,
//! so the edge dropped is a function of the program, not of the map's iteration order.
//!
//! ## The folded child's teardown
//!
//! The parent's teardown covers a sub-object, so `fold` clears the finalizer an
//! arena allocation stored into an inlined field carries: codegen constructs the
//! sub-object from the node as it stands, with nothing to register over an
//! interior address.
//!
//! ## Lending
//!
//! A child passed as argument zero is *lent*, not materialised, and survives, when two
//! already-computed facts hold: `nocapture` on the parameter (`param_ref_attrs`) — no
//! copy of the pointer outlives the call — and `no_free` on the callee (`nofree`).
//! `no_free` is required on top, because `nocapture` permits a callee to `free` the
//! pointer it was handed: against a sub-object that is a `free` of an interior pointer.
//! Anything unresolvable — a trait dispatch, an indirect call, a native shim with no
//! body — answers no on both.

mod fold;
mod gate;
mod run;
mod scan;
#[cfg(test)]
mod source_tests;

pub use run::is_inlined;
pub(crate) use run::run;
