//! How an HIR type becomes an LLVM type, and how the two representations of it
//! — the SSA one and the stored one — are read back.
//!
//! Grouped here because the answer is one fact per HIR type, and it is answered
//! in one place: [`HirTypeMapper`] holds the mapping, [`rtti_tag`] the hidden
//! tag slot a class struct carries, [`decl_types`] the struct definitions built
//! from it, and [`nullable`] the representation a `T | null` that has no spare
//! sentinel is given. A lowerer that needs the shape of a type reaches for this
//! family rather than re-deciding it (CONV-001).
//!
//! [`HirTypeMapper`]: table::HirTypeMapper

pub(crate) mod array_storage;
mod callable;
pub(crate) mod decl_types;
pub(crate) mod nullable;
mod rtti_tag;
mod table;

pub(in crate::hir_codegen) use callable::FailShape;
pub(crate) use table::HirTypeMapper;
