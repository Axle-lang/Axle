//! LLVM intrinsics and module-level emission helpers.
//!
//! Hosts the FP-flag attacher (`fast_math`), the lifetime-intrinsic
//! emitter (`lifetime`, `@llvm.lifetime.start/end`), the `@llvm.assume`
//! emitter (`assume`), and the `@llvm.memcpy.inline` emitter
//! (`memcpy_inline`). These straddle "attribute" and "instruction
//! emission" and are grouped here as a residual bucket.

pub mod assume;
pub mod fast_math;
pub mod lifetime;
pub mod memcpy_inline;
