//! Cross-platform SIMD dispatch — multi-versioned kernels selected
//! once at startup via CPU feature detection.
//!
//! # Goal
//!
//! Let `axle_codegen` emit a single `call __axle_simd_<op>_<shape>` for
//! an operation whose exact answer needs an instruction the compiled
//! target may lack — the fused multiply-add of a build without FMA. Each
//! symbol is a thin trampoline that loads a function pointer (filled in at
//! startup by [`__axle_simd_init`]) and tail-calls the best implementation
//! for the host CPU.
//!
//! Horizontal reductions are not here: codegen emits them inline as the
//! fixed halving tree the language defines them by, which is both faster
//! than a call and the same bits on every CPU.
//!
//! # Why a folder, not one file
//!
//! Each kernel family lives in its own submodule, which holds every
//! target-feature variant of that family (baseline and AVX2+FMA side by
//! side). Reading the FMA dispatch shouldn't drag in CPU probing.
//!
//! ```text
//! simd_dispatch/
//! ├── mod.rs            — public init + dispatch-table re-export
//! ├── cpu_features.rs   — cpuid probe + CpuLevel enum
//! ├── level_cap.rs      — the ceiling a test or a user puts on the probed level
//! ├── fma.rs            — fused multiply-add per (elem, lanes)
//! ├── fused_f32.rs      — the `f32` kernel of a host with no FMA unit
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
//! `axle_codegen_lowering::functions::main_prologue`).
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
mod fused_f32;
pub(crate) mod level_cap;
#[cfg(test)]
mod operands_tests;
mod vmath;

use core::sync::atomic::{AtomicU8, Ordering};

/// The host's CPU level as an ordinal (`CpuLevel::ordinal`), written by
/// [`__axle_simd_init`] and read by the switch at the head of every function
/// that carries an `x86-64-v3` copy. `0` until the probe runs, so a read before
/// it takes the compiled-level copy, which runs on every host.
///
/// The generated code loads it without an atomic instruction. The entry thread
/// stores it as the first statement of `main`, before any user code or thread
/// exists, and a later call to [`__axle_simd_init`] stores the same value
/// again, so a plain load never sees a level in transition.
#[no_mangle]
#[allow(non_upper_case_globals)]
pub static __axle_simd_cpu_level: AtomicU8 = AtomicU8::new(0);

/// Initialise the SIMD dispatch tables for the current host. Called
/// from generated `main` as its first statement — see
/// `axle_codegen_lowering::functions::main_prologue::emit_simd_init`.
///
/// Idempotent: every re-entry probes the host again, picks the same
/// level, and rewrites the same per-shape function pointers. The
/// per-slot `Ordering::Release` store on the install side pairs with
/// `Ordering::Acquire` loads in the trampolines, which is enough
/// because a slot only ever holds a whole, stateless `fn`.
///
/// Every FMA variant fuses each lane with one rounding, so the kernel a
/// host is given never changes a result.
///
/// The probe is held to the cap a test or a user set ([`level_cap`]) before
/// either half reads it, so a capped run takes the copies *and* the kernels of
/// the lower level. The cap only lowers: raising the level past the host's
/// would run an instruction the host does not have.
#[no_mangle]
pub extern "C" fn __axle_simd_init() {
    let host = cpu_features::detect_host().capped(level_cap::cap());
    fma::install(host.fma);
    __axle_simd_cpu_level.store(host.level.ordinal(), Ordering::Release);
}

#[cfg(test)]
mod tests {
    use axle_common::limits;

    use super::cpu_features::CpuLevel;

    /// The switches compare the byte with the shared constants: the ordinal the
    /// runtime writes for a v3 or v4 host must be that constant, and the ladder
    /// must order the way the comparison `>=` assumes.
    #[test]
    fn test_cpu_level_ordinal_matches_the_v3_constant_and_the_ladder() {
        assert_eq!(CpuLevel::V3.ordinal(), limits::SIMD_CPU_LEVEL_V3);
        assert_eq!(CpuLevel::V4.ordinal(), limits::SIMD_CPU_LEVEL_V4);
        assert!(CpuLevel::V4.ordinal() > CpuLevel::V3.ordinal());
        assert!(CpuLevel::V2.ordinal() < limits::SIMD_CPU_LEVEL_V3);
        assert!(CpuLevel::Baseline.ordinal() < CpuLevel::V2.ordinal());
    }
}
