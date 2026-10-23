//! Error message templates and builders for repeated diagnostics.
//!
//! Every message that appears more than once, and every phrase weaving a HIR
//! id or symbol name into a fixed template, lives here so a rewording is one
//! edit: `msg::struct_layout_missing(id)`, never an inline `format!`.
//!
//! Grouped by the question a message answers; the top-level module
//! flat-re-exports everything so call sites stay on `error::msg::FOO`.
//!
//! * [`layout`]     — id-table / struct-layout lookup misses: sema should
//!                    have populated the entry and did not.
//! * [`runtime`]    — runtime / ABI / `super` / `self` failures.
//! * [`cast`]       — cast / coercion / category-mismatch.
//! * [`builtin`]    — builtin / system / printf / spawn / await
//!                    dispatcher.
//! * [`exception`]  — `throw` / `catch` / `?.` / `Namespace::variant`
//!                    / diamond-merge.
//! * [`linker`]     — LLVM PassManager / linker / bitcode /
//!                    object-emit / temp-dir.
//! * [`invariants`] — a compiler fault: sema and codegen stopped agreeing
//!                    on a fact one of them stamped. Split again by the
//!                    subsystem whose contract broke — see its own index.
//! * [`gate_violations`] — HIR shapes a sema gate should have rejected
//!                    + `super` / `spawn` lowering preconditions.
//!
//! [`layout`] and [`invariants`] sit next to each other and answer opposite
//! questions: a lookup that found nothing, against a table that was found and
//! is internally wrong. The fix differs — one is a missing registration, the
//! other two passes that drifted.

mod builtin;
mod cast;
mod exception;
mod gate_violations;
mod invariants;
mod layout;
mod linker;
mod runtime;

pub use builtin::*;
pub use cast::*;
pub use exception::*;
pub use gate_violations::*;
pub use invariants::*;
pub use layout::*;
pub use linker::*;
pub use runtime::*;
