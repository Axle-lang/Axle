//! Expression-level lowerings.
//!
//! Houses the `HirExprKind` dispatcher plus every expression-shape
//! lowering that doesn't fit one of the more specialised
//! sub-modules (`aggregates/`, `assignment/`, `mem/`, `ops/`,
//! `loops/`, `concurrency/`, `match_expr` lives here for now).
//!
//! The 13 files were collected here by Phase J.1 of the codegen
//! audit reorg: before the move they were flat at the
//! `hir_codegen/` root, mixed in with unrelated foundational
//! files (`types.rs`, `slot.rs`, …). Filenames are preserved
//! verbatim except `dispatch_expr.rs` → `dispatcher.rs` which
//! reads better at the new path.

pub mod args;
pub mod calls;
pub mod casts;
pub mod control;
pub mod dispatcher;
pub mod leaves;
pub mod logic;
pub mod match_expr;
pub mod numeric;
pub mod range_value;
pub mod rtti;
pub mod strings;
pub mod stubs;
pub mod super_call;

// ── Compat re-exports for the Phase J.1 reorg ────────────────────
// The 13 lowering files moved here from `hir_codegen/`'s root used
// `super::ProgramCodegen` / `super::runtime_call` / `super::ops` /
// `super::mem` / etc. to reach siblings at the old root. After the
// move `super` resolves to this `expr/` module rather than
// `hir_codegen`. These re-exports keep the legacy path syntax
// working without an exhaustive sweep of the 28 affected import
// sites — a follow-up commit can migrate them to
// `super::super::foo` (or absolute paths) and drop the aliases.
//
// `#[allow(unused_imports)]` is intentional: the descendants
// reach these via `super::Foo`, which the unused-import lint
// doesn't credit back to the `pub(crate) use` here.

#[allow(unused_imports)]
pub(crate) use super::{
    aggregates, alloca, allocation, array_storage, assignment, builtins, concurrency, decl_types,
    dispatch_stmt, exceptions, exit, free_stmt, functions, loops, mem, ops, optimization, refcount,
    runtime_call, slot, spill, synchronized, termination, types,
};
#[allow(unused_imports)]
pub(crate) use super::{
    ArithCacheKey, Cleanup, EmitFnCtx, HeapPtrSlot, LoopContext, ProgramCodegen,
};
// `compile_hir_to_module` lives at hir_codegen root, reached from
// `mod tests` blocks inside the moved files via
// `super::super::compile_hir_to_module`.
#[allow(unused_imports)]
pub(crate) use super::compile_hir_to_module;
