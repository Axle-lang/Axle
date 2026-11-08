//! How an HIR type becomes an LLVM type, and how its two representations (the
//! SSA one and the stored one) are read back: [`HirTypeMapper`] holds the
//! mapping, [`rtti_tag`] the hidden tag slot of a class struct, [`decl_types`]
//! the struct definitions, [`nullable`] the form of a `T | null` with no spare
//! sentinel.
//!
//! [`HirTypeMapper`]: table::HirTypeMapper

pub(crate) mod array_storage;
mod callable;
pub(crate) mod decl_types;
pub(crate) mod nullable;
mod rtti_tag;
mod table;
mod union_storage;

pub(in crate::hir_codegen) use callable::{AbiParam, FailShape};
pub(crate) use table::HirTypeMapper;
