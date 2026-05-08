//! Read-only analyses — passes that produce a derived set
//! (`may_throw` predicate) without mutating the `HirProgram`.

pub mod may_throw;
pub mod purity;
pub mod tail_call;
pub mod termination;
