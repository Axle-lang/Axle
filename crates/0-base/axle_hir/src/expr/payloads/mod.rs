//! Payload structs and small enums carried by `HirExprKind` variants, one file
//! per language family. Each struct names the operator family or shape and keeps
//! the discriminant enum thin: `HirExprKind::ArithBinary(payload)` boxes only the
//! payload pointer.
//!
//! Exit invariant: every payload is re-exported here, so a caller names a payload
//! through `expr::payloads` or directly through `expr`.

mod access;
mod alloc;
mod arena_finalizer;
mod call;
mod concurrency;
mod control;
mod handover;
mod operators;
#[cfg(test)]
mod tests;
mod type_ops;
mod window_check;

pub use access::*;
pub use alloc::*;
pub use call::*;
pub use concurrency::*;
pub use control::*;
pub use handover::*;
pub use operators::*;
pub use type_ops::*;
