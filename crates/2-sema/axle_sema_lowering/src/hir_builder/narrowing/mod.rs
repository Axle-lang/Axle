//! What a branch condition proves about a binding, held per lexical frame.
//!
//! Two narrowing kinds, each a carrier plus the reader that fills it out of a
//! bool `HirExpr`:
//!
//! - [`null_scope`] — `Nullable<T>` bindings proven non-null, filled by
//!   [`null_propagate`] and consumed by the member-access paths through
//!   [`null_scope::receiver_is_proven_non_null`].
//! - [`type_scope`] — class bindings proven to be a specific subclass, filled
//!   by [`type_propagate`] and consumed by the identifier read.
//!
//! The four share one shape deliberately: the two propagators answer the same
//! two entry points, and a site that narrows one kind narrows the other beside
//! it. That the pair is one family is what makes the frame discipline
//! checkable — the balanced doors in
//! [`crate::hir_builder::ctx::scope_doors`] push and pop these frames together,
//! so no narrowing outlives the branch that established it.
//!
//! Re-exported flat at the folder's root, so `hir_builder::<name>` keeps
//! resolving wherever the family files a module.

pub mod null_propagate;
pub mod null_scope;
pub mod type_propagate;
pub mod type_scope;
