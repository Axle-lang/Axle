//! The codegen context — the state one HIR-to-LLVM emission threads through,
//! and the mechanisms that read and mutate it.
//!
//! The carriers nest here. [`program_codegen`] holds the program-wide one (the
//! borrowed HIR and the indices derived from it beside [`module_cg`], the LLVM
//! module, builder and type mapper); [`emit_state`] the per-function state it swaps between
//! bodies, with the side tables that state carries; [`emit_fn_ctx`] the guard
//! that brackets a body lowering around them; and [`cache`] the block-scoped
//! memo family the per-function state owns.
//!
//! The remaining modules are the method families on `ProgramCodegen` and the
//! mechanisms they drive — addressing a binding or a function, loading and
//! storing through the kernel, declaring a runtime extern, pinning a target,
//! draining an exit chain. They live beside the state they touch rather than
//! under a language construct, because they serve every construct. The
//! attribute vocabulary they are not: it belongs to the derivers that write it,
//! and lives with them under `optimization::attrs`.
//!
//! No shape fact is decided here: a fact codegen consumes was
//! stamped by an `axle_sema` pass and is read through `read`. What
//! this folder holds is the state the emission mutates and the addressing that
//! reaches it.
//!
//! The carrier types are re-exported at the crate root so a call site writes
//! `use super::ProgramCodegen`; the cache family's member modules keep their own
//! address under `ctx::cache::`.

pub(crate) mod cache;
pub(crate) mod cleanup;
mod cleanup_chain;
mod compile_passes;
mod emit_fn_ctx;
mod emit_state;
mod layout_oracle;
pub(crate) mod llvm_helpers;
mod local_index;
mod module_cg;
mod module_target;
mod program_codegen;
pub(crate) mod resolve;
mod runtime_decl;
mod scope_stacks;
mod shared_functions;
mod synth_state;

pub(crate) use cache::{
    block_cache_state,
    cache_keys::{ArithCacheKey, CastCacheKey, CastOp, GepBounds, GepCacheKey, GepIndex, GepShape},
};
pub(crate) use emit_fn_ctx::EmitFnCtx;
pub(crate) use emit_state::{CaughtExceptionOwner, Cleanup, HeapPtrSlot, LoopContext};
pub(crate) use scope_stacks::{ExitRelease, ExitReleaseId, LeftTry, PendingException, TryScope};
// `EmitState` is deliberately not re-exported: `ProgramCodegen.state` is its
// only access path, so a change to its visibility fails at the boundary site.
pub(crate) use module_cg::ArenaGlobals;
pub(crate) use program_codegen::ProgramCodegen;
