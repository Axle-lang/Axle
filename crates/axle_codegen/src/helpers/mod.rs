//! Codegen helpers — general LLVM-IR primitives that are reused by
//! multiple emit paths (loops, array/struct alloc, etc.) and are not
//! specific to any one AST variant.

pub(crate) mod block_builder;
pub(crate) mod inheritance;
pub(crate) mod name_mangling;
