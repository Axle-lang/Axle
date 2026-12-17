//! Moving a run of statements out of its function into one of its own: what
//! the run does ([`scan`]) and how its captures cross the call ([`capture`]).
//!
//! `branch_outline` moves the heavy branch of a small function out under its
//! admission rule. That rule reads the scan, and the call binds through the
//! capture table, so what a run touches and how a capture is passed have one
//! answer.

pub(in crate::hir_passes) mod capture;
pub(in crate::hir_passes) mod refusal;
pub(in crate::hir_passes) mod scan;
