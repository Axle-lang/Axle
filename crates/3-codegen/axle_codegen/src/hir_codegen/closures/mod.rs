//! Capturing-closure lowering — `HirExprKind::Closure`,
//! `HirExprKind::EnvCapture`, and `HirStmtKind::DropClosureEnv`.
//!
//! A capturing lambda value is the uniform fat pointer `{ ptr code, ptr
//! env }` (the same representation as a bare [`HirExprKind::FnValue`]),
//! except its `env` half points at a heap or stack **environment** struct
//! holding the captured bindings. Sema stamps every shape decision — the
//! capture set, each field type, and the storage tier — so this module
//! only transcribes it.
//!
//! **Invariant the stack tier rests on.** An `EnvTier::Stack` environment is
//! an entry-block alloca of the *creating* frame, so a closure value holding
//! it must not outlive that frame. Nothing in codegen checks this: sema's
//! escape analysis stamps `Stack` only where it proved the closure confined
//! (`hir_passes::escape::promoter`, on `closure.escape.is_confined()`), and
//! everything else keeps the heap tier. A `Stack` stamp on an escaping
//! closure is a use-after-return, not a leak — which is the direction that
//! makes the analysis's own conservative answer `Heap`.
//!
//! ## Module map
//!
//! - [`create`] — builds the environment in the creating frame, stores each
//!   capture into it, and assembles the fat value with the hoisted function's
//!   code pointer (which already carries the trailing-`ptr env` closure ABI).
//! - [`capture`] — runs inside a hoisted body: the environment is the trailing
//!   LLVM parameter, so it GEPs field `i` and loads it.
//! - [`drop_env`] — frees a heap environment at scope exit, releasing each
//!   co-owned `Shared<T>` field first.
//! - [`env_layout`] — the environment struct type both sides derive from, so
//!   the store side and the load side agree by identity rather than by two
//!   derivations that happen to match.

mod capture;
mod create;
mod drop_env;
mod env_layout;

// Public surface used by `expr::dispatcher` / `stmt::dispatcher`.
pub(in crate::hir_codegen) use capture::lower_env_capture;
pub(in crate::hir_codegen) use create::lower_closure;
pub(in crate::hir_codegen) use drop_env::lower_drop_closure_env;
