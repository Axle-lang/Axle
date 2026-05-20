//! LLVM intrinsics and module-level emission helpers.
//!
//! Currently hosts the FP-flag attacher (`fast_math`) and the
//! lifetime-intrinsic emitter (`lifetime`, which calls
//! `@llvm.lifetime.start/end`). These straddle "attribute" and
//! "instruction emission" and are grouped here as a residual bucket.

pub mod assume;
pub mod fast_math;
pub mod lifetime;
pub mod memcpy_inline;
