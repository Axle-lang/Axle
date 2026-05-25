//! Read-only analyses — passes that produce a derived set
//! (`may_throw` predicate) without mutating the `HirProgram`.
//!
//! # Run order
//!
//! Every analysis here runs **after** the structural rewrite phase
//! (`super::transforms`). The split is load-bearing for two passes
//! in particular:
//!
//! - [`termination`] expects each block's last statement to be its
//!   real terminator — any future transform that injects synthetic
//!   trailing statements (drop / cleanup insertion for refcounted
//!   bindings being the obvious upcoming case) must rewrite the HIR
//!   *before* termination runs, otherwise the analysis sees the
//!   pre-drop tail and mis-classifies fall-through paths.
//! - [`tail_call`] requires the call expression to be the syntactic
//!   tail of its enclosing function; a drop / cleanup inserted after
//!   the call would invalidate every tail-call decision the pass
//!   makes.
//!
//! Adding a new transform that inserts statements: land it in
//! `super::transforms`, not here.

pub mod alloc_routing;
pub mod arena_usage;
pub mod ctor_init;
pub mod index_signedness;
pub mod loop_unroll;
pub mod ffi_string_ownership;
pub mod inline_decision;
pub mod loop_arena_scope;
pub mod loop_shape;
pub mod main_signature;
pub mod may_throw;
pub mod param_abi_attrs;
pub mod purity;
pub mod subclass_closure;
pub mod tail_call;
pub mod termination;
