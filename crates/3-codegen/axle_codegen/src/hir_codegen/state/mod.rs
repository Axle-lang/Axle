//! Where a binding's value lives, and what a whole module shares.
//!
//! [`slot`] classifies a local or a parameter into the storage the rest of
//! codegen addresses it by — the one answer every reader of a binding takes
//! (CONV-027's write-once rule, at the granularity of a function). [`spill`]
//! is the one way a value with no address is given one, and
//! [`shared_state`] names the module-scope globals a whole binary shares:
//! state, not data, so there is one copy per module and no per-instance
//! lifetime to reason about.

pub(crate) mod shared_state;
pub(crate) mod slot;
pub(crate) mod spill;
