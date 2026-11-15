//! The reading surface onto the HIR — one function per stamped fact.
//!
//! # Pipeline role
//!
//! Every fact codegen consumes was stamped on the HIR by an `axle_sema` pass, and
//! this folder is where the stamps are read. A lowerer asks
//! `read::class::handle_ctor(cg, ty)`; it does not open `cg.hir` nor re-derive
//! from a type's shape or a symbol's spelling. A fact has exactly one reader,
//! whose signature names it, so "which pass feeds this?" is one grep.
//!
//! # Entry / exit invariants
//!
//! Every function is a pure read: it borrows `cg`, emits no IR, and returns the
//! stamped value or the field's own default. A fact the HIR does not carry has no
//! function here: a reader that must compute one is deciding, and belongs in
//! sema.
//!
//! [`ProgramCodegen::current_fn`], [`ProgramCodegen::current_local`] and
//! [`ProgramCodegen::type_def`] answer *which node*; these functions answer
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

#[cfg(test)]
mod tests;
