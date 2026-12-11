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

pub(crate) mod align_md;
pub(crate) mod branch_weights;
pub(crate) mod dereferenceable_md;
pub(crate) mod invariant_md;
pub(crate) mod nonnull_md;
pub(crate) mod noundef_md;
pub(crate) mod range_md;
pub(crate) mod tbaa;
pub(crate) mod unpredictable_md;
