//! Error message templates and builders for repeated diagnostics.
//!
//! Production-grade codegen errors should never be "a string written
//! in place twice". Every message that appears more than once, and
//! every structured phrase that weaves a HIR id / symbol name into a
//! fixed template, lives here so renaming the spelling is a single
//! edit and grep stays useful. Prefer `msg::struct_layout_missing(id)`
//! to inline `format!("struct layout for TypeId({}) missing", ty.0)`.
//!
//! Grouped by the question a message answers, not by when it was added;
//! the top-level module flat-re-exports everything so call sites stay on
//! the short `error::msg::FOO` path without naming the sub-module.
//!
//! * [`layout`]     — id-table / struct-layout lookup misses: sema should
//!                    have populated the entry and did not.
//! * [`runtime`]    — runtime / ABI / `super` / `self` failures.
//! * [`cast`]       — cast / coercion / category-mismatch.
//! * [`builtin`]    — builtin / system / printf / spawn / await
//!                    dispatcher.
//! * [`exception`]  — `throw` / `free` / `?.` / `Namespace::variant`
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
