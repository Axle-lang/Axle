//! Cross-platform SIMD dispatch — multi-versioned kernels selected
//! once at startup via CPU feature detection.
//!
//! # Goal
//!
//! Let `axle_codegen` emit a single `call __axle_simd_<op>_<shape>`
//! per SIMD operation. Each symbol is a thin trampoline that loads a
//! function pointer (filled in at startup by [`init`]) and tail-calls
//! the best implementation for the host CPU.
//!
//! # Why a folder, not one file
//!
//! Each kernel family (FMA, horizontal reductions, …) lives in its
//! own submodule. Inside each submodule, the implementations are
//! grouped by target-feature tier (`baseline`, `v3` / AVX2+FMA,
//! `v4` / AVX-512). Reading the FMA dispatch shouldn't drag in the
//! reduce code; reading the reduce code shouldn't drag in CPU
//! probing.
//!
//! ```text
//! simd_dispatch/
//! ├── mod.rs            — public init + dispatch-table re-export
//! ├── cpu_features.rs   — cpuid probe + CpuLevel enum
//! ├── fma.rs            — fused multiply-add per (elem, lanes)
//! └── reduce.rs         — horizontal reductions per (elem, lanes, op)
//! ```
//!
//! # Cross-platform contract
//!
//! - **x86_64** : `cpuid` probe at startup; dispatch by `CpuLevel`.
//! - **aarch64 / others** : `init` is a no-op and every kernel
//!   resolves to a single portable LLVM-intrinsic-backed variant.
//!   When NEON-specific kernels land they slot in here without
//!   touching the public API surface.
//!
//! # Init sequencing
//!
//! [`init`] must run before any SIMD call site executes. The codegen
//! emits a call to it as the first statement of `main`. Calling it
//! more than once is safe — the dispatch table is idempotent under
//! `Relaxed` stores because every variant of a given op produces the
//! same observable result; the only thing that can change between
//! redundant `init` calls is which kernel runs (and they're all
//! equivalent up to runtime cost).
//!
//! # SAFETY
//!
//! All trampolines are `unsafe extern "C"`: callers (the codegen-
//! generated IR) must pass pointers obeying the per-op contract
//! documented on each `__axle_simd_*` symbol. Mismatched alignment /
//! length is undefined behaviour at the kernel boundary.

pub mod cpu_features;
pub mod fma;
pub mod reduce;

use cpu_features::CpuLevel;

/// Initialise the SIMD dispatch tables for the current host. Called
/// from generated `main` as its first statement — see
/// `axle_codegen::hir_codegen::functions::main_prelude`.
///
/// Idempotent: re-running picks the same level and rewrites the same
/// function pointers. `Relaxed` stores are sufficient because the
/// resolved variants are functionally equivalent.
#[no_mangle]
pub extern "C" fn __axle_simd_init() {
    let level = cpu_features::detect();
    fma::install(level);
    reduce::install(level);
}

/// Re-export the detected level so other runtime modules (logging,
/// diagnostics) can show what the program is running on.
pub fn current_level() -> CpuLevel {
    cpu_features::detect()
}
