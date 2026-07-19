//! `axle.toml` — re-exported from `axle_project`.
//!
//! The manifest type and its loader live in the shared `axle_project`
//! crate so the CLI and the LSP read the same project description. This
//! module keeps the historical `axle_cli::manifest::Manifest` path.

pub use axle_project::manifest::*;
