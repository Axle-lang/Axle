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
pub mod lower_ctx;
pub mod options;
pub mod scope_doors;
pub mod snapshot;
pub mod synthesis_guards;
pub mod type_declarations;

pub(crate) use callable::CallableResolution;
pub(crate) use generics::InstantiationKey;
pub(crate) use lower_ctx::LowerCtx;
pub(crate) use options::LoweringOptions;
pub use options::{EntryPoint, OptionalPasses, TrivialInlining, UnreachedBodies};
pub(crate) use scope_doors::Guard;
pub(crate) use snapshot::LowerFnCtx;
pub(crate) use synthesis_guards::ParentBlock;

pub(crate) use super::tables::{FieldLayoutEntry, IdTable, MethodEntry, Sight, SignatureTable};
