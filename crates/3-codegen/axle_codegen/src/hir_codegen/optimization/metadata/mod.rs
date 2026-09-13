//! Per-instruction LLVM metadata attachers.
//!
//! Every module here stamps an `!xxx` metadata node on a load /
//! store / branch / call instruction once codegen has produced it.
//! No control-flow logic — only attribute application.

pub mod align_md;
pub mod branch_weights;
pub mod dereferenceable_md;
pub mod invariant_md;
pub mod nonnull_md;
pub mod noundef_md;
pub mod range_md;
pub mod tbaa;
