//! Facts that cross a call — what a callee publishes, and what a caller reads.
//!
//! [`interface`] fixes the canonical key layout every stored summary is written
//! in. [`size_ctx`] recognises the `ContainerSize` chain in the HIR and
//! [`size_effect`] derives per-callee size effects from it. [`whole_program`] is
//! the greatest fixpoint over loop invariants and entry preconditions together —
//! neither proves alone because each needs the other. [`accessor_stamp`]
//! recognises each container-accessor shape once and stamps it on the function, so
//! its consumers read a field instead of each walking every body.
//! [`sealed_callees`] is the single gate for concluding an entry fact from recorded
//! call sites, and [`call_world`] the premise it rests on: whether the direct calls
//! are all the calls.

pub(crate) mod accessor_stamp;
pub(crate) mod call_world;
pub(crate) mod interface;
pub(crate) mod sealed_callees;
#[cfg(test)]
mod sealed_callees_tests;
pub(crate) mod size_ctx;
pub(crate) mod size_effect;
pub(crate) mod whole_program;
