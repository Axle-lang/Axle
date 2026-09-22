//! Expression-level lowerings.
//!
//! Houses the `HirExprKind` dispatcher plus every expression-shape
//! lowering that does not have its own dedicated sibling module.
//! Specialised flavours live under `aggregates/`, `assignment/`,
//! `mem/`, `ops/`, `loops/`, `concurrency/`; everything else —
//! including `match_expr` — sits here.

pub mod args;
pub mod calls;
pub mod casts;
pub mod control;
pub mod dispatcher;
pub mod fn_value;
pub mod layout_query;
pub mod leaves;
pub mod logic;
mod match_enum;
pub mod match_expr;
mod match_pattern;
mod narrow_guard;
pub mod numeric;
pub mod range_value;
pub mod rtti;
pub mod strings;
pub mod stubs;
pub mod super_call;
pub mod trait_dispatch;

// ── The re-export wall ──
// The lowering files in this directory reach helpers (`ProgramCodegen`,
// `runtime_call`, `ops`, `mem`, …) that live one level up in `hir_codegen`.
// Naming them here makes `use super::ProgramCodegen` resolve inside a child,
// so a child's `use` block addresses one module rather than two.
//
// `#[allow(unused_imports)]` is load-bearing: a child reaches these through
// `super::Foo`, a path the unused-import lint does not credit back to the
// `pub(crate) use` that made it resolve. That is also the wall's cost — it
// cannot say which of its names is still reached, so nothing here goes red
// when one stops being.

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
// `crate::compile_hir_to_module`.
#[allow(unused_imports)]
pub(crate) use super::compile_hir_to_module;
