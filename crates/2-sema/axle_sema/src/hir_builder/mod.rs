//! AST → HIR construction.
//!
//! [`build_hir_with_opts`] (re-exported as [`crate::analyze_with_opts`])
//! consumes a pure AST and produces an owned [`axle_hir::HirProgram`] + the
//! accumulated [`crate::SemanticError`] list.
//!
//! Most modules file by the phase they serve: [`passes`] the declaration-level
//! pre-passes and [`pipeline`] their driver; [`expr`] / [`stmt`] the lowering
//! dispatchers, one thematic module per AST variant; [`type_def`] / [`function`]
//! a declaration, [`types`] a written type; [`synthesis`] / [`stdlib_class`] /
//! [`synth_dtor`] what no source wrote; [`annotation`] what an `@<name>` means;
//! [`visibility`] a member's reach; [`int_eval`] a literal expression's value.
//! The rest file by the state they carry: [`ctx`] the [`ctx::LowerCtx`] and the
//! doors onto it, [`tables`] the name / signature / cross-crate tables, [`scope`] the
//! name → symbol frames, [`narrowing`] / [`bounds`] the facts a condition
//! proves.
//!
//! [`api`] is this root's own surface — [`AnalyzeOptions`] and the three doors
//! that start a run, re-exported so their public paths keep their spelling.
//! Four more sit at this root with no sibling family: [`declaration_visitor`],
//! the walker [`passes`] and [`synthesis`] both ride; [`module_key`], the
//! `(crate, file)` pair a visibility check compares; [`rebound`], whether a body
//! re-binds a name, asked once because the declaration has already picked its
//! slot shape by the time the body is walked; and [`util`], the cross-pass
//! helpers with no other home.

pub mod annotation;
mod api;
pub mod bounds;
pub mod ctx;
pub mod declaration_visitor;
pub mod expr;
pub mod function;
pub mod int_eval;
mod module_key;
pub mod narrowing;
mod passes;
mod pipeline;
pub(crate) mod rebound;
pub mod scope;
pub mod stdlib_class;
pub mod stmt;
pub(crate) mod synth_dtor;
mod synthesis;
pub mod tables;
pub mod type_def;
pub mod types;
pub(crate) mod util;
pub(crate) mod visibility;

pub use api::{
    build_hir_recovering_with_opts, build_hir_with_opts, build_workspace_with_opts, AnalyzeOptions,
    CrateInput,
};
pub use narrowing::{null_propagate, null_scope, type_propagate, type_scope};
pub use passes::declared_bindings::{declared_bindings, DeclaredBindings};
pub use tables::exports;

pub(crate) use ctx::LowerCtx;
