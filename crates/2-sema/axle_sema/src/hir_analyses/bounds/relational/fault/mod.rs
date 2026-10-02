//! Conditional-fault elision — a callee that faults (null / throw / trap) only
//! under a relational guard `P`, and the caller that proves `¬P`.
//!
//! [`fault_summary`] is the general extraction: the leading guard clause of any
//! function, read as the exact condition a caller can discharge.
//! [`interproc_fault`] turns those into the entry facts a caller intersects over
//! its call sites. [`fault_lower`] spends the discharge — retargeting the `?? d`
//! read, and the `set` write channel beside it.

pub(crate) mod fault_lower;
pub(crate) mod fault_summary;
pub(crate) mod interproc_fault;
