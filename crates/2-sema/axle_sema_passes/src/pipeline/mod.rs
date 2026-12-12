//! The ordered run of every table over one program — the one door a driver
//! takes into this crate.
//!
//! [`ProgramRun`] is the sequence; [`checks_schedule`] is the blocking-check
//! table it runs between the pre-check and post-check transforms; and
//! [`whole_order`] is the one reading of the order that spans all four tables,
//! where the tier rules have something to say and a per-table check does not.

mod checks_schedule;
mod program_run;
mod whole_order;

pub use crate::hir_analyses::crate_symbols::CrateSymbols;
pub use crate::hir_passes::config::PipelineConfig;
pub use program_run::{ProgramRun, RunRequest};
pub use whole_order::report_if_invalid;
