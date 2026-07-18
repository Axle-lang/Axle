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
//! - [`node_id::NodeId`] — opaque AST node identity.
//!
//! [`Span`]: axle_diagnostics::Span
//! [`SourceId`]: axle_diagnostics::SourceId
//! [`SourceMap`]: axle_diagnostics::SourceMap

pub mod abi;
pub mod hashing;
pub mod id_alloc;
pub mod lang;
pub mod limits;
pub mod node_id;
pub mod profiling;
pub mod target_features;
pub mod vectorize;

pub use abi::resolve_symbol;
pub use lang::{Mutability, OwnershipKind};
pub use node_id::NodeId;
pub use profiling::{timed, PassSample, Profiler};
pub use target_features::SimdCapabilities;
pub use vectorize::VectorizeHint;
