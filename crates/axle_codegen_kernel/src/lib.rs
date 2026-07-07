//! LLVM IR construction kernel — Layer 0 (L0 KERNEL).
//!
//! The low-level, HIR-agnostic **mechanism** on which `axle_codegen`
//! builds its lowerers. It owns the raw LLVM plumbing a back-end
//! repeats — appending basic blocks, branching, sealing φ-nodes,
//! loading / storing — behind a small carrier ([`FnBuilder`]) that holds
//! the `Context` + `Builder` and exposes chained, intention-named
//! operations. It references neither the HIR nor any Axle type: the
//! decision *what* to emit stays in `axle_codegen` (which reads the
//! HIR); this crate only *assembles* the IR it is told to.
//!
//! Modules:
//! - [`builder`] — [`FnBuilder`], the IR-assembly carrier, the typed
//!   `expect_*` downcasts (the `IrResult` alternative to inkwell's
//!   panicking `into_*_value()`), plus [`IrError`] (mapped back to
//!   `CodegenError` by one `From` on the codegen side).
//! - [`diamond`] — [`diamond::Diamond`], the 2-way control-flow diamond
//!   φ-seal, decoupled from `ProgramCodegen`.
//! - [`layout`] — [`layout::AbiLayout`], the datalayout-driven ABI
//!   size / alignment oracle a back-end queries for concrete `align N`
//!   / `dereferenceable(N)` operands.

#![forbid(unsafe_code)]

pub mod builder;
pub mod diamond;
pub mod layout;

#[cfg(test)]
mod tests;

pub use builder::{
    expect_aggregate_struct, expect_float, expect_int, expect_ptr, expect_struct, expect_vector,
    FnBuilder, IrError, IrResult, PhiSeal,
};
pub use diamond::Diamond;
pub use layout::AbiLayout;
