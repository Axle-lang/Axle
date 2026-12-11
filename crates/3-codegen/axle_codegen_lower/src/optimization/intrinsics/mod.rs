//! LLVM intrinsics and module-level emission helpers.
//!
//! Hosts the FP-flag attacher (`fast_math`), the lifetime-intrinsic
//! emitter (`lifetime`, `@llvm.lifetime.start/end`), the `@llvm.assume`
//! emitter (`assume`), and the always-inlined constant-length
//! `@llvm.memcpy.inline` / `@llvm.memset.inline` emitters
//! (`memcpy_inline` / `memset_inline`). These straddle "attribute" and
//! "instruction emission" and are grouped here as a residual bucket.
//!
//! The two `.inline` emitters share one contract, and it is what separates
//! them from the plain intrinsics: the length operand must be a compile-time
//! constant, and LLVM is required to inline the copy as a load+store (or a wide
//! vector store) — no libc call is emitted however the inliner's cost model
//! would otherwise have preferred the call form.

pub(crate) mod assume;
pub(crate) mod fast_math;
pub(crate) mod lifetime;
pub(crate) mod memcpy_inline;
pub(crate) mod memset_inline;
