//! The AST→HIR carrier and the doors onto it.
//!
//! [`LowerCtx`] holds the state; each sibling module here owns **one** of its
//! concerns and carries the `impl LowerCtx` block that reaches it, so the
//! rules a piece of state obeys sit beside the state itself rather than in one
//! undifferentiated carrier file:
//!
//! * [`options`] — the caller's request, write-once.
//! * [`function_ctx`] / [`snapshot`] — the per-function half and its save /
//!   restore across a nested function.
//! * [`narrowing`] — the balanced scope, guard and `unsafe` doors.
//! * [`diagnostics`] — the error sink and the user-facing type rendering.
//! * [`generics`] — the monomorphisation caches and their one key grammar.
//! * [`synthesis_guards`] — stdlib-class re-entry, balanced by construction.
//! * [`callable`] — callable-name resolution.

pub mod callable;
pub mod diagnostics;
pub mod function_ctx;
pub mod generics;
pub mod lower_ctx;
pub mod narrowing;
pub mod options;
pub mod snapshot;
pub mod synthesis_guards;

pub(crate) use callable::CallableResolution;
pub(crate) use generics::InstantiationKey;
pub(crate) use lower_ctx::LowerCtx;
pub(crate) use options::LoweringOptions;
pub(crate) use snapshot::LowerFnCtx;
pub(crate) use synthesis_guards::ParentBlock;

pub(crate) use super::tables::{FieldLayoutEntry, IdTable, MethodEntry, Sight, SignatureTable};
