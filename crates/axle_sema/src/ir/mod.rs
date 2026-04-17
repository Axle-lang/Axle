//! Symbolic Intermediate Representation (IR) — thin re-export layer
//! on top of [`axle_hir`].
//!
//! The concrete types (TypedProgram, CallGraph, FieldResolution,
//! OwnershipMap, etc.) now live in the `axle_hir` crate so both sema
//! (producer) and codegen / safety (consumers) can depend on the HIR
//! without codegen needing to depend on sema. See audit §S1.8.
//!
//! This module preserves the historical `axle_sema::ir::*` surface
//! for existing callers; new code should import from `axle_hir`
//! directly.

pub use axle_hir::{
    CallGraph, FieldResolution, OwnershipMap, ResolvedCallTarget, ResolvedField, Storage,
    TypedProgram,
};

pub mod call_graph {
    pub use axle_hir::call_graph::*;
}

pub mod field_resolution {
    pub use axle_hir::field_resolution::*;
}

pub mod ownership_map {
    pub use axle_hir::ownership_map::*;
}
