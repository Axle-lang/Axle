//! Layer: L3 — Infrastructure — concrete implementations and driver-shared tools.
//! Depends on: axle_codegen_core (L0), axle_codegen_llvm_kernel (L0), axle_common (L1),
//! axle_diagnostics (L1), axle_hir (L1), axle_link (L3).
//!
//! The lowering of a typed HIR program into in-memory LLVM modules. It runs no
//! pass pipeline, emits no object and links nothing: the driver in
//! `axle_codegen` does those to the modules this crate returns.
//!
//! Three passes — declare LLVM struct types for every user type
//! (`decl_types`), declare every `HirFunction`'s signature, then emit each
//! body through the exhaustive expression / statement dispatchers. Runtime
//! symbols are declared lazily on first use (`runtime`, `builtins`). The
//! carrier types (`ProgramCodegen`, `EmitState`, `EmitFnCtx`, side tables) live
//! in `ctx` and are re-exported so sub-modules can `use super::Foo`.
//!
//! [`compile_hir_to_module`] is the entry point; it returns once the module is
//! populated with a frozen function table and verified IR. Every lowerer reads
//! the facts sema stamped and re-derives no shape decision, and the expression
//! and statement dispatchers are exhaustive, so a new HIR variant stops the
//! build until it is handled.
//!
//! # `lower_*` vs `emit_*`
//!
//! **`lower_*`** is HIR → LLVM value (returns `Value` / `Function` / another
//! kernel handle the caller threads on); the per-`HirStmtKind` handlers
//! (`lower_if`, `lower_return`) are also `lower_*` for dispatcher consistency
//! even though they return `()`.
//!
//! **`emit_*`** is a pure side-effect on the builder (unit or `Result<(),
//! CodegenError>`). A `fn emit_*` returning a value is a rename candidate.

#![allow(clippy::doc_overindented_list_items)]

mod abi_resolver;
pub mod attribution;
pub mod error;
pub mod labels;
mod opt_level;
mod options;
mod program;
mod test_support;
pub mod units;

mod aggregates;
mod alloc;
mod assignment;
mod builtins;
mod closures;
mod concurrency;
mod ctx;
mod exceptions;
mod exit;
mod expr;
mod functions;
mod loops;
mod mem;
mod ops;
mod optimization;
mod read;
mod runtime;
mod state;
mod stmt;
mod types;
mod vector_builtins;

// Flat re-exports: call sites name these at the crate root. A submodule
// with no such reader (`expr::calls`, `alloc::stack`) keeps its one address.
pub(crate) use alloc::{free as free_stmt, heap as allocation, refcount};
pub(crate) use expr::{dispatcher as dispatch_expr, numeric};
pub(crate) use runtime::{call_builder as runtime_call, synchronized};
pub(crate) use stmt::dispatcher as dispatch_stmt;

// Readers name the families under `types/`, `state/` and `exit/` by their own
// role (`array_storage`, `nullable`, `slot`), so the grouping costs them nothing.
pub(crate) use exit::termination;
pub use state::shared_state;
pub(crate) use state::{slot, spill};
pub(crate) use types::{array_storage, decl_types, nullable};

// Carrier and side-table types are re-exported so sub-modules write
// `use super::ProgramCodegen` and a reorganised `ctx/` costs no call site.
pub(crate) use ctx::{
    ArenaGlobals, ArithCacheKey, Cleanup, EmitFnCtx, HeapPtrSlot, LoopContext, ProgramCodegen,
};

pub use opt_level::OptLevel;
pub use optimization::attrs::names::FN_ALLOC_FAMILY;
pub use optimization::runtime_attrs;
pub use options::{CodegenOptions, ReleaseSize, VectorKernels};
pub use program::{
    compile_hir_to_module, compile_hir_to_module_with_meta,
    compile_hir_to_module_with_meta_and_opts,
};
