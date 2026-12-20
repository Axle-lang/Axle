//! Themed factories on `SemanticError`. Each submodule declares an
//! `impl SemanticError` block grouping diagnostics by family
//! (`types`, `ownership`, `flow`, …). Rust merges the blocks at
//! compile time, so callers see a single `SemanticError::*` surface
//! and stay agnostic to the split.

mod access;
mod annotation;
mod arith;
pub mod async_rules;
mod bounded;
mod bounds;
mod concurrency;
mod conversion;
mod exception;
mod flow;
mod globals;
mod integer_intent;
pub mod internal;
pub mod layout;
mod memory;
mod name;
pub mod narrowing;
pub mod oop;
pub mod ownership;
pub mod pattern;
mod simd;
mod target;
mod trait_binding;
mod tuple;
pub mod types;
mod unsupported;
