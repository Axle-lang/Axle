//! Leaf-expression lowerings.
//!
//! Leaf cases were pulled out of `expr/dispatcher.rs` so the
//! dispatcher narrows to a pure `match HirExprKind` router. The
//! leaves split by shape:
//!
//!   * `literals` — every scalar literal: `IntLiteral`,
//!     `FloatLiteral`, `BoolLiteral`, `CharLiteral`,
//!     `NullLiteral`. Routing even the one-line bool / char /
//!     null cases here keeps the dispatcher a pure router that
//!     emits no IR itself.
//!   * `string_literal` — `StringLiteral` + the shared
//!     `intern_cstring` helper used by `builtins/print.rs`.
//!   * `locals` — `Local` / `Param` reads, dispatching through
//!     the `slot::{LocalSlot, ParamSlot}` carriers and the
//!     per-block load cache.

pub mod globals;
pub mod literals;
pub mod locals;
pub mod string_literal;

// Compat re-exports — see `expr/mod.rs` for the rationale of
// the descendants reaching their codegen siblings via
// `super::ProgramCodegen` etc.
#[allow(unused_imports)]
pub(crate) use super::ProgramCodegen;
