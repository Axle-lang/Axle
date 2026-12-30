//! The AST→HIR carrier and the doors onto it.
//!
//! [`LowerCtx`] holds the state; each sibling module here owns **one** of its
//! concerns and carries the `impl LowerCtx` block that reaches it, so the rules
//! a piece of state obeys sit beside the state itself rather than in one
//! undifferentiated carrier file.

pub mod callable;
pub mod crate_ctx;
pub mod diagnostics;
pub mod function_ctx;
pub mod generics;
mod known_names;
pub mod lower_ctx;
pub mod options;
pub mod scope_doors;
pub mod snapshot;
pub mod synthesis_guards;
pub mod type_declarations;

pub(crate) use callable::CallableResolution;
pub(crate) use generics::{GenericOwner, InstantiationKey};
pub(crate) use lower_ctx::LowerCtx;
pub use options::LoweringOptions;
pub(crate) use scope_doors::Guard;
pub(crate) use snapshot::LowerFnCtx;
pub(crate) use synthesis_guards::ParentBlock;

pub(crate) use super::tables::{FieldLayoutEntry, IdTable, MethodEntry, Sight, SignatureTable};
