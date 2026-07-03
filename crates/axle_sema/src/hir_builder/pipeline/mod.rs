//! Sema pipeline orchestration — the named-stage driver
//! ([`orchestrate::SemaPipeline`], front half in [`front`]) and the
//! declarative blocking-check schedule ([`checks_schedule`]).

mod checks_schedule;
mod front;
mod orchestrate;
mod support;

pub(crate) use orchestrate::SemaPipeline;
pub(crate) use support::CrateFront;
