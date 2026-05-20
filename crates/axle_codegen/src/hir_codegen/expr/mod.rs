//! Expression-level lowerings.
//!
//! Houses the `HirExprKind` dispatcher plus every expression-shape
//! lowering that doesn't fit one of the more specialised
//! sub-modules (`aggregates/`, `assignment/`, `mem/`, `ops/`,
//! `loops/`, `concurrency/`, `match_expr` lives here for now).
//!
//! The 13 files were collected here from the `hir_codegen/` root
//! where they had been mixed in with unrelated foundational files
//! (`types.rs`, `slot.rs`, …). Filenames are preserved verbatim
//! except `dispatch_expr.rs` → `dispatcher.rs` which reads better
//! at the new path.

pub mod args;
pub mod calls;
pub mod casts;
pub mod control;
pub mod diamond;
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

// ── Compat re-exports so descendants can keep using `super::Foo` ──
// The lowering files in this directory reach sibling helpers
// (`ProgramCodegen`, `runtime_call`, `ops`, `mem`, …) that actually
// live one level up in `hir_codegen`. Re-exporting them here lets a
// child say `use super::ProgramCodegen` without naming the parent
// module explicitly.
//
// `#[allow(unused_imports)]` is intentional: the descendants reach
// these via `super::Foo`, which the unused-import lint doesn't
// credit back to the `pub(crate) use` here.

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
