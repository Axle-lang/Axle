//! Sema pipeline orchestration — the named-stage driver
//! ([`orchestrate::SemaPipeline`], front half in [`front`]), the declarative
//! blocking-check table ([`checks_schedule`]), and the one reading of the order
//! that spans all four tables ([`whole_order`]) — where the tier rules have
//! something to say and a per-table check does not.

mod checks_schedule;
mod clean_program;
mod exports;
mod front;
mod orchestrate;
mod support;
mod whole_order;

pub(crate) use orchestrate::SemaPipeline;
pub(crate) use support::CrateFront;
