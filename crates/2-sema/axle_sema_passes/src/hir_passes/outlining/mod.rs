//! Moving a run of statements out of its function into one of its own: what
//! the run does ([`scan`]) and how its captures cross the call ([`capture`]).
//!
//! `branch_outline` moves the heavy branch of a small function out. A pass
//! reads the one scan and binds through the one table, so two passes cannot
//! disagree on what a run touches or on how a capture is passed.

pub(in crate::hir_passes) mod capture;
pub(in crate::hir_passes) mod refusal;
pub(in crate::hir_passes) mod scan;
