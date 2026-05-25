//! Allocation primitives — stack, heap, free, refcount.
//!
//! Gathered the four flat files (`alloca.rs`, `allocation.rs`,
//! `free_stmt.rs`, `refcount.rs`) under one folder to reflect their
//! shared concern:
//! every entry here either reserves storage, releases it, or
//! adjusts a refcount tied to a heap-allocated value. Filenames
//! shortened (`alloca` → `stack`, `allocation` → `heap`, `free_stmt`
//! → `free`) since the `alloc::` prefix already conveys the topic.

pub mod arena_inline;
pub mod array_free;
pub mod free;
pub mod heap;
pub mod refcount;
pub mod stack;
pub mod transitions;

// Compat re-exports — see `expr/mod.rs` for rationale.
#[allow(unused_imports)]
pub(crate) use super::compile_hir_to_module;
#[allow(unused_imports)]
pub(crate) use super::{
    aggregates, array_storage, assignment, builtins, concurrency, decl_types, dispatch_stmt,
    exceptions, exit, expr, functions, loops, mem, ops, optimization, runtime_call, slot, spill,
    synchronized, termination, types,
};
#[allow(unused_imports)]
pub(crate) use super::{
    ArithCacheKey, Cleanup, EmitFnCtx, HeapPtrSlot, LoopContext, ProgramCodegen,
};
