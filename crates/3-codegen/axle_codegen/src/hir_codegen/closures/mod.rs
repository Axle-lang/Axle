//! Capturing-closure lowering — `HirExprKind::Closure`,
//! `HirExprKind::EnvCapture`, and `HirStmtKind::DropClosureEnv`.
//!
//! A capturing lambda value is the fat pointer `{ ptr code, ptr env }` of a
//! bare [`HirExprKind::FnValue`](axle_hir::HirExprKind::FnValue), whose `env`
//! points at a heap or stack environment struct holding the captures. Sema
//! stamps the capture set, each field type and the tier; this module only
//! transcribes them.
//!
//! **The stack tier's invariant.** An `EnvTier::Stack` environment is an alloca
//! of the *creating* frame, so its closure must not outlive that frame. Nothing
//! here checks it: sema's escape analysis stamps `Stack` only for a confined
//! closure (`hir_passes::memory::escape::promoter`) and everything else keeps
//! `Heap`, since a `Stack` stamp on an escaping closure is a use-after-return.
//!
//! [`env_layout`] is the one environment struct type, so the store side
//! ([`create`]) and the load side ([`capture`]) agree by identity;
//! [`drop_env`] releases each co-owned `Shared<T>` field, then the block.

mod capture;
mod create;
mod drop_env;
mod env_layout;

pub(in crate::hir_codegen) use capture::lower_env_capture;
pub(in crate::hir_codegen) use create::lower_closure;
pub(in crate::hir_codegen) use drop_env::lower_drop_closure_env;

#[cfg(test)]
mod tests;
