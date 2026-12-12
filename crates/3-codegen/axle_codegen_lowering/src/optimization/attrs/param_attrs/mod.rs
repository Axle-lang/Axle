//! Per-parameter LLVM attribute derivers, split by the evidence they read:
//!
//!   - [`annotated`] — `noalias`, from `abi_attrs.noalias` (the source
//!                     `@noalias` OR-ed with the structural lone-`own`-pointer
//!                     rule decided in `axle_sema_passes::hir_analyses::param_abi_attrs`).
//!   - [`nullness`]  — `nonnull` / `noundef`, from `abi_attrs.nonnull` /
//!                     `.noundef`.
//!   - [`ref_attrs`] — `readonly` / `writeonly` / `nocapture`, from sema's
//!                     `param_ref_attrs` writes-through + escape proof.
//!   - [`dereferenceable`] — `dereferenceable(n)` / `align(n)`, from the same
//!                     non-null stamp plus the pointee's class layout.
//!   - [`value_window`] — `range(iN lo, hi)`, from sema's `window_claims` stamp on
//!                     a bounded integer parameter and the width of its slot.
//!
//! Each answers for **one slot** with data: no LLVM context, no attachment.
//! [`walk::contribute`] is the single walk that asks LLVM what shape a slot is and
//! files every answer into the plan, so a parameter's whole attribute set is
//! one entry a test can compare instead of a result readable only from printed
//! IR.

pub(crate) mod annotated;
pub(crate) mod dereferenceable;
pub(crate) mod nullness;
pub(crate) mod ref_attrs;
mod walk;

pub(crate) use walk::{contribute, SlotShape};
