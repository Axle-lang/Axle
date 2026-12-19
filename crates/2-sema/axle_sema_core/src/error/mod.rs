//! Sema diagnostics.
//!
//! Public surface (re-exported via `crate::*`):
//!
//! * [`ErrorCode`] — numeric `Exxxx` classification.
//! * [`SemanticError`] — diagnostic value with optional hint.
//!
//! Internal layout:
//!
//! * [`code`] — the `ErrorCode` enum.
//! * [`diag`] — the `SemanticError` struct, its `new` / `with_hint`
//!   constructors, the `Display` impl, and the `def_error!` macro
//!   used by the themed factories below.
//! * [`msg`] — themed `impl SemanticError` blocks, one submodule
//!   per diagnostic family (types, ownership, flow, …).

pub mod code;
mod code_wire;
pub mod diag;
pub mod msg;

pub use code::ErrorCode;
pub use diag::{NameKind, SemanticError, SemanticErrorData, DEFAULT_PRIMARY_LABEL};

pub use diag::program_start_span;
