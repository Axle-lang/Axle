//! Per-instruction LLVM metadata attachers.
//!
//! Every module here stamps an `!xxx` metadata node on a load /
//! store / branch / call instruction once codegen has produced it.
//! No control-flow logic — only attribute application.
//!
//! Each attacher is fallible the same way and only that way: LLVM can refuse
//! the attach, which surfaces as [`CodegenError`](crate::error::CodegenError).
//! The refusal belongs to the
//! family, so an attacher's own doc is left for the stamp it applies and what
//! it declines to apply it to.

pub mod align_md;
pub mod branch_weights;
pub mod dereferenceable_md;
pub mod invariant_md;
pub mod nonnull_md;
pub mod noundef_md;
pub mod range_md;
pub mod tbaa;
pub mod unpredictable_md;
