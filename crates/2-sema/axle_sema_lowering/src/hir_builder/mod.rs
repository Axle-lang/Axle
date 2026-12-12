//! AST → HIR construction.
//!
//! Consumes a pure AST and produces an owned [`axle_hir::program::HirProgram`] + the
//! accumulated [`crate::SemanticError`] list. Private to this crate: a caller
//! enters through [`crate::lowering`].
//!
//! Most modules file by the phase they serve: [`pre_passes`] the declaration-level
//! pre-passes; [`expr`] / [`stmt`] the lowering
//! dispatchers, one thematic module per AST variant; [`type_def`] / [`function`]
//! a declaration, [`types`] a written type; [`synthesis`] / [`stdlib_class`]
//! what no source wrote; [`annotation`] what an `@<name>` means;
//! [`visibility`] a member's reach.
//! The rest file by the state they carry: [`ctx`] the [`ctx::LowerCtx`] and the
//! doors onto it, [`tables`] the name / signature / cross-crate tables, [`scope`] the
//! name → symbol frames, [`narrowing`] / [`bounds`] the facts a condition
//! proves.
//!
//! Three sit at this root with no sibling family: [`declaration_visitor`],
//! the walker [`pre_passes`] and [`synthesis`] both ride; [`module_key`], the
//! `(crate, file)` pair a visibility check compares; [`rebound`], whether a body
//! re-binds a name, asked once because the declaration has already picked its
//! slot shape by the time the body is walked.

pub(crate) mod annotation;
pub(crate) mod bounds;
pub(crate) mod ctx;
pub(crate) mod declaration_visitor;
pub(crate) mod expr;
pub(crate) mod function;
mod module_key;
pub(crate) mod narrowing;
pub(crate) mod pre_passes;
pub(crate) mod rebound;
pub(crate) mod scope;
pub(crate) mod stdlib_class;
pub(crate) mod stmt;
pub(crate) mod synthesis;
pub(crate) mod tables;
pub(crate) mod type_def;
pub(crate) mod types;
pub(crate) mod visibility;

pub use narrowing::{null_propagate, null_scope, type_propagate, type_scope};
pub use tables::exports;
