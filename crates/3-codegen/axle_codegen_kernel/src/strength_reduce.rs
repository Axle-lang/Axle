//! Integer division strength-reduction constants.
//!
//! The number theory (`signed_magic_64`) lives in `axle_common::strength_reduce`
//! — the single source shared by this codegen kernel (compile-time constant
//! divisors, `hir_codegen::ops::const_div`) and the runtime helper
//! `axle_sdiv_magic` (loop-invariant runtime divisors). Re-exported here so the
//! back-end's existing `axle_codegen_kernel::support::signed_magic_64` path is unchanged.

pub use axle_common::strength_reduce::signed_magic_64;
