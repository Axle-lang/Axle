//! Moving a run of statements out of its function into one of its own: what
//! the run does ([`scan`]) and how its captures cross the call ([`capture`]).
//!
//! Two passes move code out, each under its own admission rule:
//! `branch_outline` (the heavy branch of a small function) and
//! `simd_multiversion`'s loop outlining (a hot loop, so it alone takes the
//! `x86-64-v3` copy). Both read the one scan and bind through the one table,
//! so they cannot disagree on what a run touches or on how a capture is
//! passed. The admission differs by when each runs: loop outlining comes after
//! `param_passing` and refuses a by-address parameter, `branch_outline` comes
//! before it, so no parameter is by address yet for its admission to read.

pub(in crate::hir_passes) mod capture;
pub(in crate::hir_passes) mod refusal;
pub(in crate::hir_passes) mod scan;
