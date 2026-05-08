//! Leaf-expression lowerings.
//!
//! Phase E.1-E.3 of the codegen-audit reorg pulled the leaf
//! cases out of `expr/dispatcher.rs` so the dispatcher narrows
//! to a pure `match HirExprKind` router. The leaves split by
//! shape:
//!
//!   * `literals` — `IntLiteral` / `FloatLiteral`. The 1-line
//!     `BoolLiteral` / `CharLiteral` / `NullLiteral` cases
//!     stay inline at the dispatcher; extracting them would
//!     trade one match arm for one function call without a
//!     readability win.
//!   * `string_literal` — `StringLiteral` + the shared
//!     `intern_cstring` helper used by `builtins/print.rs`
//!     (E.4 migration).
//!   * `locals` — `Local` / `Param` reads, dispatching through
//!     the `slot::{LocalSlot, ParamSlot}` carriers and the
//!     per-block load cache.

pub mod literals;
pub mod locals;
pub mod string_literal;

// Compat re-exports — see `expr/mod.rs` for the rationale of
// the descendants reaching their codegen siblings via
// `super::ProgramCodegen` etc.
#[allow(unused_imports)]
pub(crate) use super::ProgramCodegen;
