//! Heap allocation as one unit: the call, its attributes, and the refusal check.

pub(crate) mod checked_alloc;

pub use checked_alloc::{emit_checked_alloc, AllocLabels, AllocRequest};
