//! Layer: L1 — Data / core — types and traits, no side effects.
//! Depends on: nothing in-workspace.
//!
//! Common domain types and utilities — Layer 1 (L1 DOMAIN).
//!
//! Shared across all compiler phases with zero infrastructure coupling.
//!
//! [`Span`], [`SourceId`], [`SourceMap`] and the rest of the position
//! machinery live in `axle_diagnostics`. Each consumer crate declares
//! an explicit dependency on `axle_diagnostics` and imports those
//! types directly; `axle_common` does not re-export them.
//!
//! What stays here:
//! - [`abi`] — runtime symbol names and ABI constants.
//! - [`int_kind::IntKind`] — a machine integer's width and signedness, and the
//!   two's-complement algebra that follows. Here rather than in the type system
//!   because six phases ask the same question of an integer type and each used
//!   to answer it from its own `match`.
//! - [`node_id::NodeId`] — opaque AST node identity.
//! - [`target::Target`] — the operating system and architecture of a build,
//!   asked by project resolution (which port of a module tree compiles), by
//!   sema (which `@target(…)` declarations stay), by a back end (which triple)
//!   and by the link (which linker). One copy, because they must not disagree.
//! - [`relocation::Reloc`] — the relocation model, which a back end emits
//!   under and the link line must agree with.
//!
//! [`Span`]: axle_diagnostics::Span
//! [`SourceId`]: axle_diagnostics::SourceId
//! [`SourceMap`]: axle_diagnostics::SourceMap

pub mod abi;
pub mod edit_distance;
pub mod hashing;
pub mod id_alloc;
pub mod int_kind;
pub mod journal;
pub mod lang;
pub mod layout;
pub mod limits;
pub mod node_id;
pub mod profiling;
pub mod redact;
pub mod relocation;
pub mod span_width;
pub mod strength_reduce;
pub mod target;
pub mod target_axis;
pub mod target_features;
pub mod target_predicate;
pub mod vectorize;
pub mod word;
pub mod word_access;

/// Cross-crate ABI / layout contract tests — runtime-checked companions to the
/// compile-time `const _: () = assert!(...)` guards in [`limits`], locking the
/// *relationships* between the centralized constants (header tiling, allocation
/// tiers, the arena-mark bit layout, the runtime-symbol table).
#[cfg(test)]
mod contract_tests;

pub use abi::resolve_symbol;
pub use int_kind::{IntBits, IntKind};
pub use lang::{DataInit, Mutability, OwnershipKind, Visibility};
pub use node_id::NodeId;
pub use profiling::{timed, PassSample, Profiler};
pub use target::Platform;
pub use target_features::SimdCapabilities;
pub use vectorize::VectorizeHint;
