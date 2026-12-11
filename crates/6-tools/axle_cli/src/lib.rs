//! Layer: L4 — Handlers — user entry points.
//! Depends on: axle_diagnostics (L1), axle_lexer (L2), axle_parser (L2), axle_ast (L1), axle_sema (L2), axle_sema_decisions (L2), axle_project (L3), axle_fmt (L3), axle_codegen (L3), axle_link (L3), axle_hir (L1), axle_hir_exports (L1), axle_hir_core (L1), axle_common (L1), axle_stdlib (L3), axle_stdlib_drift (L4), axle_runtime (L3), axle_bench (L4).
//!
//! Axle CLI library - provides pipeline and utilities for the compiler

pub mod build_cache;
pub mod errors;
pub mod manifest;
pub mod pipeline;
pub mod port_audit;
pub mod profile_dump;
pub mod profile_map;
pub mod project;
pub mod stdlib_guard;
