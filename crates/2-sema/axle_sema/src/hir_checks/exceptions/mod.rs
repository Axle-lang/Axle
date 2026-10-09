//! The exception circuit — **E0005** coverage and **E0001** separation.
//!
//! [`exception_check`] decides *where* a throw is covered, riding the
//! class-identity questions [`exception_taxonomy`] answers and, for the
//! exceptions a `Future` handle carries, the launches [`handle_origins`]
//! traces it to; [`type_circuit`] rejects a `base` edge that crosses the class
//! and exception circuits. Both key on `TypeId`, so sema's verdict stays
//! aligned with codegen's `catch` dispatch.

pub mod exception_check;
mod exception_taxonomy;
pub(in crate::hir_checks) mod handle_origins;
pub mod type_circuit;
