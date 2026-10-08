//! Allocation primitives — stack, heap, free, refcount.
//!
//! Every entry here either reserves storage, releases it, or
//! adjusts a refcount tied to a heap-allocated value. The submodule
//! names drop the `alloc` prefix the path already conveys: `stack`
//! (alloca), `heap` (allocation), `free`.

pub mod arena_alloc;
pub mod arena_finalizer;
pub mod arena_inline;
pub mod arena_ops;
pub mod array_free;
pub mod dtor;
pub mod free;
pub mod heap;
pub mod refcount;
pub mod site;
pub mod stack;
pub mod tier_resolver;
pub mod transitions;

#[cfg(test)]
mod tests;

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
