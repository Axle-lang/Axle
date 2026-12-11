//! AST → HIR construction.
//!
//! [`build_hir_with_opts`] (wrapped by [`crate::analyze_with_opts`])
//! consumes a pure AST and produces an owned [`axle_hir::HirProgram`] + the
//! accumulated [`crate::SemanticError`] list.
//!
//! Most modules file by the phase they serve: [`passes`] the declaration-level
//! pre-passes and [`pipeline`] their driver; [`expr`] / [`stmt`] the lowering
//! dispatchers, one thematic module per AST variant; [`type_def`] / [`function`]
//! a declaration, [`types`] a written type; [`synthesis`] / [`stdlib_class`]
//! what no source wrote; [`annotation`] what an `@<name>` means;
//! [`visibility`] a member's reach.
//! The rest file by the state they carry: [`ctx`] the [`ctx::LowerCtx`] and the
//! doors onto it, [`tables`] the name / signature / cross-crate tables, [`scope`] the
//! name → symbol frames, [`narrowing`] / [`bounds`] the facts a condition
//! proves.
//!
//! [`api`] is this root's own surface — [`AnalyzeOptions`] and the three doors
//! that start a run, re-exported so their public paths keep their spelling.
//! Three more sit at this root with no sibling family: [`declaration_visitor`],
//! the walker [`passes`] and [`synthesis`] both ride; [`module_key`], the
//! `(crate, file)` pair a visibility check compares; [`rebound`], whether a body
//! re-binds a name, asked once because the declaration has already picked its
//! slot shape by the time the body is walked.

pub(crate) mod annotation;
mod api;
pub(crate) mod bounds;
pub(crate) mod ctx;
pub(crate) mod declaration_visitor;
pub(crate) mod expr;
pub(crate) mod function;
mod module_key;
pub(crate) mod narrowing;
mod passes;
mod pipeline;
pub(crate) mod rebound;
pub(crate) mod scope;
pub(crate) mod stdlib_class;
pub(crate) mod stmt;
mod synthesis;
pub(crate) mod tables;
pub(crate) mod type_def;
pub(crate) mod types;
pub(crate) mod visibility;

pub use api::{
    build_hir_recovering_with_opts, build_hir_with_opts, build_workspace_with_opts, AnalyzeOptions,
    CrateInput,
};
pub use ctx::{EntryPoint, OptionalPasses, TrivialInlining, UnreachedBodies};
pub use narrowing::{null_propagate, null_scope, type_propagate, type_scope};
pub use passes::declared_bindings::{declared_bindings, DeclaredBindings};
pub use tables::exports;

pub(crate) use ctx::LowerCtx;
