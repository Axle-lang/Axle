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
//! ├── reduce.rs         — horizontal reductions per (elem, lanes, op)
//! └── vmath.rs          — `sin` / `cos` over four `f32` lanes, named by the vectoriser
//! ```
//!
//! # Cross-platform contract
//!
//! - **x86_64** : `cpuid` probe at startup; dispatch by `CpuLevel`.
//! - **aarch64 / others** : `init` installs the baseline kernels, so every
//!   kernel resolves to a single portable LLVM-intrinsic-backed variant.
//!   When NEON-specific kernels land they slot in here without
//!   touching the public API surface.
//!
//! # Init sequencing
//!
//! [`__axle_simd_init`] installs the best kernel each shape has on this host,
//! and codegen emits a call to it as the first statement of `main` (see
//! `axle_codegen::hir_codegen::functions::main_prologue`).
//!
//! A trampoline reached before it finds a null slot and runs the baseline
//! kernel instead, so a missing init costs the vectorised path and never
//! correctness. That is why each trampoline's null check is load-bearing
//! rather than defensive: it is the whole of what makes the ordering above a
//! preference and not a precondition.
//!
//! Calling it more than once is safe. The slot writes are `Release` and the
//! trampolines' loads `Acquire` — the pair states the publication explicitly,
//! though there is no data behind the pointer for it to order: a slot holds
//! the address of a `fn` that was whole before the program started.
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
mod vmath;

/// Initialise the SIMD dispatch tables for the current host. Called
/// from generated `main` as its first statement — see
/// `axle_codegen::hir_codegen::functions::main_prologue::emit_simd_init`.
///
/// Idempotent: every re-entry probes the host again, picks the same
/// level, and rewrites the same per-shape function pointers. The
/// per-slot `Ordering::Release` store on the install side pairs with
/// `Ordering::Acquire` loads in the trampolines, which is enough
/// because a slot only ever holds a whole, stateless `fn`.
///
/// The variants are not bit-identical everywhere: every FMA kernel fuses
/// each lane with one rounding, but the `sum` reduction's horizontal-add
/// variant associates differently from the baseline loop, so its result can
/// differ in the last bits across CPU levels.
#[no_mangle]
pub extern "C" fn __axle_simd_init() {
    let level = cpu_features::detect();
    fma::install(level);
    reduce::install(level);
}
