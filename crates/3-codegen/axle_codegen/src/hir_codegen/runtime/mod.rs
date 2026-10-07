//! Runtime helper machinery.
//!
//! * `call_builder.rs` — the `RuntimeCall` builder + `emit_panic_msg`
//!   + `emit_runtime_guard`.
//! * `returned.rs` — a runtime call's value read at the kind its site
//!   expects, refused with a diagnostic naming the symbol.
//! * `synchronized.rs` — `synchronized` mutex lock/unlock with
//!   `Cleanup::MutexUnlock` registration.

pub mod call_builder;
pub mod returned;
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
