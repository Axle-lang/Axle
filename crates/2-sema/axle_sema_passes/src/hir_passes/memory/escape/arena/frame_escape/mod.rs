//! Frame-escape collection — the read-only walk that decides which allocations
//! must stay on the heap because the frame outlives them.
//!
//! Entry: [`collect_frame_escape`] over a function body. Exit: the
//! `HirNodeId`s that escape the **function**, each with the [`EscapeRoute`]
//! that ruled it out; every other `HeapAlloc`, whose only escape positions are
//! scope-local, is eligible for the arena rewrite in `promote.rs`.
//!
//! Submodules: [`walker`] (the state and the peel rules), [`assign`] (where a
//! store ties its value), [`visit`] (the exhaustive descent), [`collect`] (the
//! reassignment seal and the container-edge fixpoint), [`route`] (why each
//! value escapes).
//!
//! # Where this walk deliberately differs from the stack walk
//!
//! It shares the escape *rules* and the reassignment fixpoint
//! ([`crate::hir_passes::memory::escape::seal`]) with the stack stage
//! (`super::super::collector`), because a rule held by only one of them is a
//! hole in the other. Three differences remain, and each is a difference in
//! the question, not an omission:
//!
//! - **`Closure` is not an escape root here.** The stack stage treats a
//!   closure node like an allocation because it downgrades an escaping
//!   closure's heap environment to a stack one. `promote.rs` rewrites
//!   `HeapAlloc` only, so a closure environment is never arena-promoted and
//!   there is nothing here for its escape to protect.
//! - **`outlives_iteration` has no counterpart here.** It exists because
//!   stack promotion gives a whole loop ONE reused entry-block alloca, so a
//!   value published to the next iteration would be overwritten. An arena
//!   bump-allocates, so each iteration's `new` already lands at its own
//!   address and the rule would forbid nothing real.
//! - **Only the function body's tail auto-escapes**
//!   ([`walker::FrameWalker`]'s `is_fn_body_tail`), where the stack stage marks
//!   every block tail. A nested block's value is peeled by the enclosing escape
//!   position instead, which is strictly more precise; the stack stage's
//!   blanket marking is the safe side of the same question and costs it
//!   promotions, never soundness.

mod assign;
mod collect;
mod route;
mod visit;
mod walker;

pub(super) use collect::collect_frame_escape;
pub(super) use route::EscapeRoute;
