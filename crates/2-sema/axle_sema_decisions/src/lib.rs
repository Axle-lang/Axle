//! Layer: L2 — Analysis — the record the passes write beside the program.
//! Depends on: axle_common (L0), axle_hir_core (L0).
//!
//! The decision journal — what each pass concluded, **and what it refused**.
//!
//! # Pipeline role
//!
//! `axle_hir_core::stamp::Stamped` records the facts that hold, with the pass
//! and rule behind each. That covers half the question a reader actually asks.
//! The other half — *why did this optimisation not apply here* — is answered
//! here: an unapplied optimisation leaves a default value behind, and a default
//! is indistinguishable from a pass that never looked.
//!
//! One facility in the whole compiler said otherwise: `AXLE_REL_TRACE` logs
//! both outcomes of every bounds obligation, positive and negative. It is also
//! the only pass anyone can debug without reading its source. This module is
//! that idea, generalised into a queryable record instead of a stderr stream.
//!
//! # Why a thread-local, and not a parameter
//!
//! The alternative is a sink threaded through every pass signature. Fifty
//! passes would carry a parameter that a handful use, and the sink type of the
//! schedule that runs them would change for all of them. The
//! journal is a property of a *compilation run*, not of the program, so it is
//! also not a field on `HirProgram` — which is `Clone`,
//! and cloning a log is meaningless.
//!
//! Thread-local rather than global because the point of the tooling built on
//! this is to compile several variants and compare them; two variants on two
//! threads must not interleave their records.
//!
//! # Cost when off
//!
//! [`record`] takes a closure. Nothing is built, formatted or allocated unless
//! a [`Recorder`] is live on this thread — the same discipline `rel_trace!`
//! already applies to its formatting.

mod blocker;
mod entry;
mod recorder;

pub use blocker::Blocker;
pub use entry::{Decision, Outcome, Subject};
pub use recorder::{record, recorder, recording, Recorder};
