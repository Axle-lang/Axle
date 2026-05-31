//! Sema pipeline orchestration — the named-stage driver
//! ([`orchestrate`]) and the declarative blocking-check registry
//! ([`checks_run`]) extracted from the former monolithic
//! `build_with_ctx`.

mod checks_run;
mod orchestrate;

pub(crate) use orchestrate::SemaPipeline;
