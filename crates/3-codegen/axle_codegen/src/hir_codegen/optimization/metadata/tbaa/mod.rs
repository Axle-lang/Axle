//! Type-Based Alias Analysis metadata (`!tbaa`) — the tag a typed `load` /
//! `store` carries so LLVM can prove two accesses cannot alias.
//!
//! The tags form a tree rooted once per module:
//!
//! ```text
//!   !root      = !{ !"axle_root" }
//!   !i32_leaf  = !{ !"axle_i32", !root }          (per primitive)
//!   !ptr_leaf  = !{ !"axle_ptr", !root }          (one for any pointer-shaped)
//!   !i32_tag   = !{ !i32_leaf, !i32_leaf, i64 0 }  (access tag)
//! ```
//!
//! Two loads of the same primitive share a tag; two loads of different
//! primitives observe distinct tags and LLVM may assume they never alias.
//!
//! Two layered schemes reach those tags. The flat per-primitive fallback is
//! total: every typed access leaves through [`TbaaTree::attach_load`] /
//! [`TbaaTree::attach_store`] with one. The path-aware struct-field refinement
//! is the optimisation, and it only fires for a genuine `obj.field` access whose
//! parent type and byte offset are exactly known. It is sound only when every
//! field of the struct is one known scalar/pointer slot: a struct node over a
//! mixed layout would let two accesses to different fields alias. Both schemes,
//! and that invariant, are developed in the optimisation metadata page.
//!
//! Scoped `!noalias` is an extension layered on top of this once an aliasing
//! analysis stamps the required facts.
//!
//! Split: [`class`] holds the alias classification + single-slot field
//! predicate, [`tree`] the memoised metadata node cache + attachers,
//! [`plan`] the layout glue that reads codegen's struct layout to build
//! a field access plan.

mod class;
mod plan;
mod tree;

pub(in crate::hir_codegen) use plan::field_tbaa_plan;
pub(in crate::hir_codegen) use tree::AliasTag;
pub(crate) use tree::TbaaTree;
