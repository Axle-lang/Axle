//! Codegen-side context types — the program-wide carrier struct,
//! the per-function ephemeral state, and the RAII guard that
//! brackets a function lowering.
//!
//! Three sub-modules:
//!
//! * [`program_codegen`] — `ProgramCodegen`, the carrier struct
//!   that holds the LLVM module / builder / type mapper / hir
//!   reference plus the per-function `state: EmitState`. Hosts
//!   the instance methods (cache helpers, runtime declarations,
//!   the three-pass `compile` driver).
//! * [`emit_state`]      — `EmitState` (the per-function ephemeral
//!   data) plus the side-table types it carries (`LoopContext`,
//!   `Cleanup`, `HeapPtrSlot`, `TryScope`).
//! * [`emit_fn_ctx`]     — `EmitFnCtx`, the RAII guard that
//!   `functions::emit_body` constructs at body entry. Resets
//!   `state` on construction (asserts pre-cleanliness first) and
//!   on Drop (no asserts, panic-safe).
//!
//! All types are re-exported here so existing call sites that
//! reach for `super::ProgramCodegen` etc. through the
//! `hir_codegen::*` namespace keep working without churning their
//! `use` lists.

pub(crate) mod attr;
mod block_cache_state;
mod block_caches;
mod cache_api;
mod cache_api_addresses;
mod cache_api_array_spill;
mod cache_keys;
pub(crate) mod cleanup;
mod cleanup_chain;
mod emit_fn_ctx;
mod emit_state;
pub(crate) mod llvm_helpers;
mod local_index;
mod module_target;
mod predicates;
mod program_codegen;
pub(crate) mod resolve;
mod runtime_decl;

pub(crate) use cache_keys::{ArithCacheKey, CastCacheKey, CastOp, GepCacheKey, GepIndex};
pub(crate) use emit_fn_ctx::EmitFnCtx;
pub(crate) use emit_state::{Cleanup, HeapPtrSlot, LoopContext, TryScope};
// `EmitState` itself isn't named outside this crate — `ProgramCodegen.state`
// is the only access path. We intentionally don't re-export it here so a
// future change to its public-vs-internal split fails fast at the
// boundary site rather than two re-exports deep.
pub(crate) use program_codegen::{ArenaGlobals, ProgramCodegen};
