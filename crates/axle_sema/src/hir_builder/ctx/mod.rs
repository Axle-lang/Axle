//! `LowerCtx` — shared state threaded through every AST→HIR
//! conversion function as `&mut LowerCtx`.
//!
//! Split into three thematic submodules:
//! - [`lower_ctx`] — the [`LowerCtx`] struct itself and its
//!   general-purpose helpers (id allocation, error sink, type
//!   pretty-printing, lookup-or-err shortcuts).
//! - [`snapshot`] — the [`FunctionSnapshot`] / [`LowerFnCtx`]
//!   pair used to lower nested functions, plus the
//!   `save_function_state` / `restore_function_state` /
//!   `begin_function` methods that drive them.
//! - [`callable`] — the [`CallableResolution`] enum and
//!   `LowerCtx::resolve_callable` cascade.

pub mod callable;
pub mod function_ctx;
pub mod lower_ctx;
pub mod snapshot;

pub use callable::CallableResolution;
pub use function_ctx::FunctionCtx;
pub use lower_ctx::LowerCtx;
pub use snapshot::{FunctionSnapshot, LowerFnCtx};

// Re-export the naming-table types that historically lived on
// `ctx`'s public surface so call sites that read `super::ctx::IdTable`
// keep resolving without touching their `use` lists.
pub use super::tables::{FieldLayoutEntry, IdTable, MethodEntry, NamingCache, SignatureTable};
