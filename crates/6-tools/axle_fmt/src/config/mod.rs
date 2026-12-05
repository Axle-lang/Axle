//! Formatter configuration: the option set, its validation and its project resolution.

// The option set lives in `config::config`; its items are re-exported so the
// folder reads as the one `config` module.
#[allow(clippy::module_inception)]
mod config;
pub mod config_check;
mod project;

pub use config::*;
pub use project::config_for_project;
