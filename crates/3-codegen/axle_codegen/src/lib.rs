//! Layer: L3 — Infrastructure — concrete implementations and driver-shared tools.
//! Depends on: axle_codegen_llvm_kernel (L0), axle_common (L0), axle_hir (L1), axle_hir_exports (L1), axle_hir_core (L0),
//! axle_codegen_lowering (L3), axle_link (L3).
//!
//! The back end's driver: from a typed HIR program to a native artefact.
//!
//! `axle_codegen_lowering` writes the LLVM modules; this crate folds the foreign
//! bitcode into them, runs the pass pipeline, emits the objects and links
//! them. The public entry point is the [`Compiler`] builder.
//!
//! ## Output flavours
//!
//! `Compiler::compile_hir_to_*` entry points, all driven by one builder:
//!
//! - **Binary** (`compile_hir_to_binary`) — the full pipeline, linking a native
//!   executable through `binary`.
//! - **IR text** (`compile_hir_to_ir_str`) — stops after the pass pipeline;
//!   `--emit=llvm`. `compile_hir_to_ir_str_raw` prints the module as codegen
//!   emitted it, before any pass.
//! - **Bitcode** (`compile_hir_to_bitcode`) — the same module as binary `.bc`;
//!   `--emit=bitcode`.
//! - **Assembly / object** (`compile_hir_to_asm`, `compile_hir_to_object`) —
//!   the backend's output, unlinked.
//!
//! The builder's `with_opt_level` / `with_target` apply to every flavour; only
//! the binary path links.

// The crate's module docs use a hanging-indent list style (continuation lines
// align past the bullet) for table-style module listings; clippy's
// `doc_overindented_list_items` flags that alignment as excessive, so suppress
// it at crate level rather than reflowing every listing.
#![allow(clippy::doc_overindented_list_items)]

pub mod binary;
mod bitcode_link;
mod compiler;
mod error;
mod post_link;
mod timings;

// Names a caller of the driver needs without depending on the crate that owns
// them: `Reloc` names the relocation model for `Compiler::with_reloc_mode` (the
// CLI's `--pie` forces `Reloc::Pic`), `ensure_backends_for` registers a
// triple's backends early, so an unknown triple is reported against the triple
// rather than several frames inside an emit path, and `OptLevel` and
// `CodegenError` are what the builder takes and what every flavour returns.
pub use axle_codegen_llvm_kernel::annotate::{AttrKind, FnAttrPlan};
pub use axle_codegen_llvm_kernel::machine::{ensure_backends_for, Processors, Reloc};
pub use axle_codegen_lowering::error::CodegenError;
pub use axle_codegen_lowering::OptLevel;
pub use binary::{ir_to_binary, module_to_binary};
pub use bitcode_link::bitcode_bytes_for_file;
pub use compiler::{
    target_features, AllocStats, Compiler, DefaultLinkage, FinalArtifact, NativeLeaves,
    NativeTuning, Profiling,
};

use std::sync::OnceLock;

use axle_common::SimdCapabilities;

use axle_codegen_llvm_kernel::machine;

/// The SIMD capabilities of the machine the compiler runs on. A build's sema
/// takes [`Compiler::simd_capabilities`] instead, which follows the emitted
/// target; this answers for a host-tuned target only.
///
/// It lives here rather than in `axle_common` because the answer comes from
/// the back end's target machinery, and a consumer that does not emit code (the
/// LSP) defaults to
/// [`SimdCapabilities::baseline`](axle_common::SimdCapabilities::baseline)
/// instead of paying for an LLVM initialisation.
///
/// Cached: the host's feature set is fixed for the process.
pub fn host_simd_capabilities() -> SimdCapabilities {
    static CACHE: OnceLock<SimdCapabilities> = OnceLock::new();
    *CACHE.get_or_init(|| {
        let (_cpu, features) = machine::host_cpu();
        SimdCapabilities::from_feature_string(&features)
    })
}

#[cfg(test)]
mod tests;
