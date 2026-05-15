//! Read-only analyses — passes that produce a derived set
//! (`may_throw` predicate) without mutating the `HirProgram`.

pub mod arena_usage;
pub mod ctor_init;
pub mod inline_decision;
pub mod loop_shape;
pub mod main_signature;
pub mod may_throw;
pub mod param_abi_attrs;
pub mod purity;
pub mod tail_call;
pub mod termination;
