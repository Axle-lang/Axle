//! Internal invariant violations — the messages a compiler fault carries.
//!
//! Every message in this folder describes something the *compiler* got wrong,
//! never something the user wrote: a fact sema stamped that codegen read
//! differently, a table index outside the table, a kernel contract the lowerer
//! broke. They surface as [`crate::error::CodegenError::Internal`], or — for
//! the handful naming a construct the back end does not lower yet — as
//! [`crate::error::CodegenError::Unsupported`].
//!
//! Split by the *subsystem whose contract broke*, because that is what a reader
//! holding one of these messages wants next:
//!
//! * [`hir_contract`]  — a HIR node shape sema had to have refused.
//! * [`memory`]        — allocation tiers, buffer storage, the places that
//!                       address it.
//! * [`types`]         — field layout, runtime type tags, stdlib handle
//!                       classes.
//! * [`control_flow`]  — `if` / loops / `match` / compound assignment.
//! * [`concurrency`]   — closures, coroutines, spawn / await / join, unwind.
//! * [`lowering_sites`] — the operand sites a `downcast` refusal names.
//!
//! Shapes a sema *gate* should have rejected — where the diagnostic exists
//! upstream and a program merely slipped past it — live in the sibling
//! [`crate::error::msg::gate_violations`] instead. The two read alike at a call
//! site and differ in what the fix is: a gate violation is a missing check, an
//! invariant break is two passes that stopped agreeing.

mod concurrency;
mod control_flow;
mod hir_contract;
mod lowering_sites;
mod memory;
mod types;

pub use concurrency::*;
pub use control_flow::*;
pub use hir_contract::*;
pub use lowering_sites::*;
pub use memory::*;
pub use types::*;

#[cfg(test)]
mod tests;
