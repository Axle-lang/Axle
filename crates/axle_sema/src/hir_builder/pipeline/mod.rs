//! Sema pipeline orchestration — the named-stage driver
//! ([`orchestrate::SemaPipeline`]) and the declarative blocking-check
//! registry ([`checks_run`]).

mod checks_run;
mod orchestrate;
mod support;

pub(crate) use orchestrate::SemaPipeline;
pub(crate) use support::CrateFront;
