//! Common domain types and utilities — Layer 1 (L1 DOMAIN).
//!
//! Shared across all compiler phases with zero infrastructure coupling.
//!
//! Vague 1 of the rearchitecture moved [`Span`], [`SourceId`],
//! [`SourceMap`] and the rest of the position machinery to
//! `axle_diagnostics`. Each consumer crate now declares an explicit
//! dependency on `axle_diagnostics` and imports those types directly;
//! `axle_common` no longer re-exports them.
//!
//! What stays here:
//! - [`abi`] — runtime symbol names and ABI constants.
//! - [`node_id::NodeId`] — opaque AST node identity.
//!
//! [`Span`]: axle_diagnostics::Span
//! [`SourceId`]: axle_diagnostics::SourceId
//! [`SourceMap`]: axle_diagnostics::SourceMap

pub mod abi;
pub mod lang;
pub mod node_id;

pub use abi::resolve_symbol;
pub use lang::{Mutability, OwnershipKind};
pub use node_id::NodeId;
