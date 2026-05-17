//! Runtime helper machinery.
//!
//! Moved here:
//! * `call_builder.rs` (was `runtime_call.rs`) — the `RuntimeCall`
//!   builder + `emit_panic_msg` + `emit_runtime_guard`.
//! * `synchronized.rs` — `synchronized` mutex lock/unlock with
//!   `Cleanup::MutexUnlock` registration. Extracting `emit_cleanup`
//!   dispatcher into `ctx/cleanup/` is a follow-up.

pub mod call_builder;
pub mod synchronized;

// Compat re-exports — see `expr/mod.rs` for rationale.
#[allow(unused_imports)]
pub(crate) use super::{
    aggregates, alloc, array_storage, assignment, builtins, concurrency, decl_types, dispatch_stmt,
    exceptions, exit, expr, functions, loops, mem, ops, optimization, slot, spill, termination,
    types,
};
#[allow(unused_imports)]
pub(crate) use super::{
    ArithCacheKey, Cleanup, EmitFnCtx, HeapPtrSlot, LoopContext, ProgramCodegen,
};
