//! The reading surface onto the HIR — one function per stamped fact.
//!
//! # Pipeline role
//!
//! Every fact codegen consumes was decided by an `axle_sema` pass and stamped
//! on the HIR (CONV-001). This folder is where those stamps are read. A lowerer
//! asks `read::class::handle_ctor(cg, ty)` and matches the answer; it does not
//! open `cg.hir`, and it does not re-derive from a type's shape or a symbol's
//! spelling.
//!
//! Confining the access is what makes the contract mechanisable: a fact has
//! exactly one reader, whose signature names it, so "which sema pass feeds
//! this?" is answered by one grep instead of by a survey of every lowerer.
//!
//! # Entry / exit invariants
//!
//! Every function here is a pure read: it borrows `cg`, touches no builder,
//! emits no IR, and returns either a stamped value or the field's own
//! conservative default. A fact the HIR does not carry has no function here —
//! a reader that would have to compute one is a decision, and belongs in sema.
//!
//! The three addressing primitives [`ProgramCodegen::current_fn`],
//! [`ProgramCodegen::current_local`] and [`ProgramCodegen::type_def`]
//! (`super::ctx::resolve` and `super::ctx::local_index`) are the layer this
//! folder is built on: they answer *which node*, the functions here answer
//! *what it says*.
//!
//! [`ProgramCodegen::current_fn`]: super::ProgramCodegen::current_fn
//! [`ProgramCodegen::current_local`]: super::ProgramCodegen::current_local
//! [`ProgramCodegen::type_def`]: super::ProgramCodegen::type_def

pub(in crate::hir_codegen) mod class;
pub(in crate::hir_codegen) mod function;
pub(in crate::hir_codegen) mod layout;
pub(in crate::hir_codegen) mod local;
pub(in crate::hir_codegen) mod memory;
pub(in crate::hir_codegen) mod parameter;
pub(in crate::hir_codegen) mod place;
pub(in crate::hir_codegen) mod program;
