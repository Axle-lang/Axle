//! Runtime helper machinery.
//!
//! Phase J.3 of the codegen-audit reorg moved here:
//! * `call_builder.rs` (was `runtime_call.rs`) — the `RuntimeCall`
//!   builder + `emit_panic_msg` + `emit_runtime_guard` (audit
//!   §3.7's generic guard added in PG).
//! * `synchronized.rs` — `synchronized` mutex lock/unlock with
//!   `Cleanup::MutexUnlock` registration. The audit's §3.13
//!   follow-up (extract `emit_cleanup` dispatcher into
//!   `ctx/cleanup/`) is queued for PF.6.

pub mod call_builder;
pub mod synchronized;

// Compat re-exports — see `expr/mod.rs` for rationale.
#[allow(unused_imports)]
pub(crate) use super::{
    aggregates, alloc, array_storage, assignment, builtins, concurrency, decl_types,
    dispatch_stmt, exceptions, exit, expr, functions, inline_hint, loops, mem, ops,
    optimization, slot, spill, termination, types,
};
#[allow(unused_imports)]
pub(crate) use super::{
    ArithCacheKey, Cleanup, EmitFnCtx, HeapPtrSlot, LoopContext, ProgramCodegen,
};
