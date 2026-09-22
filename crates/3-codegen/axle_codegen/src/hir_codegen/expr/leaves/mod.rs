//! Leaf-expression lowerings.
//!
//! Every leaf case lives here rather than in `expr/dispatcher.rs`, which is
//! what keeps that dispatcher a pure `match HirExprKind` router that emits no
//! IR of its own. The leaves split by shape:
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

// The re-export wall, one level further down — see `expr/mod.rs` for what it
// buys and what it costs.
#[allow(unused_imports)]
pub(crate) use super::ProgramCodegen;
