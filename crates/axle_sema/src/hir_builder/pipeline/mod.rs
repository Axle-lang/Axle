//! Sema pipeline orchestration — the named-stage driver
//! ([`orchestrate::SemaPipeline`]) and the declarative blocking-check
//! schedule ([`checks_schedule`]).

mod checks_schedule;
mod orchestrate;
mod support;

pub(crate) use orchestrate::SemaPipeline;
pub(crate) use support::CrateFront;
