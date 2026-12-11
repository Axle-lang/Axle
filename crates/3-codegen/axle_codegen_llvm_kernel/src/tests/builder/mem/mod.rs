//! Addresses, pointer arithmetic, atomics and proven alignment.

pub(in crate::tests::builder) mod addr;
mod addr_guards;
mod atomics_coverage;
mod gep;
mod proven_alignment;
