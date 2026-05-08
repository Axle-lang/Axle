//! Statement-level lowerings.
//!
//! Phase J.5 of the codegen-audit reorg moved `dispatch_stmt.rs`
//! (the single 417-LOC dispatcher) here as `dispatcher.rs`. Phase
//! E.5 will split per-shape lowerings (`if_stmt`, `switch_stmt`,
//! `return_stmt`, `var_decl`, `break_continue`, `block`) into
//! sibling files so the dispatcher narrows to a pure
//! `match HirStmtKind` router.

pub mod break_continue;
pub mod dispatcher;
pub mod if_stmt;
pub mod return_stmt;
pub mod switch_stmt;
pub mod var_decl;

// Compat re-exports — see `expr/mod.rs` for rationale. The
// dispatcher reaches every codegen sibling via `super::*`; until
// it migrates to `super::super::*` paths organically, alias them
// here.
#[allow(unused_imports)]
pub(crate) use super::compile_hir_to_module;
#[allow(unused_imports)]
pub(crate) use super::{
    aggregates, alloc, array_storage, assignment, builtins, concurrency, decl_types, exceptions,
    exit, expr, functions, loops, mem, ops, optimization, runtime, slot, spill, termination, types,
};
#[allow(unused_imports)]
pub(crate) use super::{
    ArithCacheKey, Cleanup, EmitFnCtx, HeapPtrSlot, LoopContext, ProgramCodegen,
};
// Same flat-path aliases the other sub-folders use so the
// dispatcher's `super::runtime_call`, `super::synchronized`,
// `super::dispatch_expr`, `super::alloca`, etc. keep resolving.
#[allow(unused_imports)]
pub(crate) use super::{
    alloca, allocation, dispatch_expr, free_stmt, refcount, runtime_call, synchronized,
};
// expr-children aliases (pre-J.1 flat-root paths used by the dispatcher).
#[allow(unused_imports)]
pub(crate) use super::expr::{
    args, calls, casts, control, logic, match_expr, numeric, range_value, rtti, strings, stubs,
    super_call,
};
