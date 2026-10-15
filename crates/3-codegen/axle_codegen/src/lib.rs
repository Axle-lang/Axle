//! Layer: L3 — Infrastructure — concrete implementations and driver-shared tools.
//! Depends on: axle_codegen_kernel (L0), axle_common (L1), axle_diagnostics (L1), axle_hir (L1).
//!
//! LLVM IR code generation for Axle language.
//!
//! Converts HIR (produced by `axle_sema::analyze_with_opts`) into LLVM IR, then to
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

// The crate's module docs use a hanging-indent list style (continuation lines
// align past the bullet) for table-style module listings; clippy's
// `doc_overindented_list_items` flags that alignment as excessive, so suppress
// it at crate level rather than reflowing every listing.
#![allow(clippy::doc_overindented_list_items)]

mod abi_resolver;
pub mod attribution;
pub mod binary;
mod bitcode_link;
mod compiler;
mod config;
mod error;
pub mod hir_codegen;
pub mod labels;
mod post_link;
mod target;
mod timings;
pub(crate) mod units;

/// The two kernel names a driver needs without depending on the kernel
/// itself: [`Reloc`] to name the relocation model for
/// [`Compiler::with_reloc_mode`] (the CLI's `--pie` escape hatch forcing
/// `Reloc::Pic`), and `ensure_backends_for` to register a triple's backends
/// early — where an unknown triple is reported against the triple rather than
/// several frames inside an emit path.
pub use axle_codegen_kernel::annotate::{AttrKind, FnAttrPlan};
pub use axle_codegen_kernel::machine::{ensure_backends_for, Reloc};
pub use binary::{ir_to_binary, module_to_binary, runtime_lib_paths, ENV_AXLE_DEBUG_INFO};
pub use bitcode_link::bitcode_bytes_for_file;
pub use compiler::Compiler;
pub use config::OptLevel;
pub use error::CodegenError;
pub use hir_codegen::optimization::attrs::names::FN_ALLOC_FAMILY;
pub use hir_codegen::optimization::attrs::runtime_attrs::planned_runtime_attributes;
pub use target::{Arch, Platform, TargetSpec};
pub use units::{BodyRole, BodySelection, UnitPlan};

use std::sync::OnceLock;

use axle_common::SimdCapabilities;

use axle_codegen_kernel::machine;

/// Snapshot the host CPU's SIMD capability flags: what the machine the
/// compiler runs on executes. A build's sema takes
/// [`Compiler::simd_capabilities`] instead, which follows the target actually
/// emitted; this is the answer for a host-tuned target only.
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

#[cfg(test)]
mod tests;
