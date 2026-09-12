//! Layer: L3 — Infrastructure — concrete implementations and driver-shared tools.
//! Depends on: axle_codegen_kernel (L0), axle_common (L1), axle_diagnostics (L1), axle_hir (L1).
//!
//! LLVM IR code generation for Axle language.
//!
//! Converts HIR (produced by `axle_sema::analyze`) into LLVM IR, then to
//! native machine code. The public entry point is the [`Compiler`] builder.
//!
//! ## Output flavours
//!
//! The crate exposes three kinds of `Compiler::compile_hir_to_*`
//! entry points, all driven by the same builder:
//!
//! - **Binary** (`compile_hir_to_binary`) — full pipeline, links a
//!   native executable via `axle_codegen::binary`. Default.
//! - **IR text** (`compile_hir_to_ir_str`) — stops after LLVM IR
//!   text emission. Used by `--emit=llvm` and tests that snapshot
//!   the IR shape.
//! - **Bitcode** (`compile_hir_to_bitcode`) — same as IR text but
//!   in the binary `.bc` format. Used by `--emit=bitcode`.
//!
//! The builder's `with_opt_level` / `with_target` settings apply to
//! every flavour; the IR / bitcode paths skip the final
//! `binary::module_to_binary` step.

// Module-level docstrings in this crate use a hanging-indent style
// for list items where continuation lines align with the
// description column past the bullet — visually clearer for
// table-style modules listings (e.g. `functions/mod.rs`,
// `concurrency/mod.rs`). clippy's `doc_overindented_list_items`
// lint flags the alignment as excessive; suppress at crate level
// rather than reflowing the docs.
#![allow(clippy::doc_overindented_list_items)]

pub mod abi_resolver;
pub mod attribution;
pub mod binary;
mod bitcode_link;
mod compiler;
pub mod config;
pub mod error;
pub mod hir_codegen;
pub mod labels;
mod post_link;
pub mod target;
mod timings;
pub mod units;

/// Re-exported so drivers can name the relocation model for
/// [`Compiler::with_reloc_mode`] without depending on the kernel themselves
/// (the CLI's `--pie` escape hatch forcing `Reloc::Pic`).
pub use axle_codegen_kernel::machine::Reloc;
pub use binary::{ir_to_binary, module_to_binary, runtime_lib_paths, ENV_AXLE_DEBUG_INFO};
pub use bitcode_link::bitcode_bytes_for_file;
pub use compiler::Compiler;
pub use config::OptLevel;
pub use error::CodegenError;
pub use target::{Arch, Platform, TargetSpec};
pub use units::{BodyRole, BodySelection, UnitPlan};

use std::sync::OnceLock;

use axle_common::SimdCapabilities;

use axle_codegen_kernel::machine;

/// Snapshot the host CPU's SIMD capability flags so `axle_sema` can validate
/// `@vectorize(width: N)` against the actual target.
///
/// The scrape lives in this crate rather than in `axle_common` because the
/// answer comes from the back end's target machinery, and a consumer that does
/// not emit code (the LSP) defaults to
/// [`SimdCapabilities::baseline`](axle_common::SimdCapabilities::baseline)
/// instead of paying for an LLVM initialisation to populate the option.
///
/// Cached: the host CPU's feature set is fixed for the lifetime of the
/// process, and the CLI test harness runs many programs back to back.
pub fn host_simd_capabilities() -> SimdCapabilities {
    static CACHE: OnceLock<SimdCapabilities> = OnceLock::new();
    *CACHE.get_or_init(|| {
        let (_cpu, features) = machine::host_cpu();
        SimdCapabilities::from_feature_string(&features)
    })
}

/// Register the LLVM backends `triple` needs.
///
/// Re-exported from the kernel because the CLI calls it before any codegen
/// entry point does, to fail early on a triple this build has no backend for.
pub fn ensure_targets_for_triple(triple: &str) {
    machine::ensure_backends_for(triple);
}

#[cfg(test)]
mod tests;
