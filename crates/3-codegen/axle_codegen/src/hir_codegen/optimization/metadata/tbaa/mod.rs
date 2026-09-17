//! Type-Based Alias Analysis metadata (`!tbaa`).
//!
//! A win on cache-friendly workloads. Without TBAA, LLVM must assume every
//! load aliases every store, which kills CSE / LICM / vectorisation in tight
//! loops.
//!
//! ## Two layered schemes
//!
//! **Flat per-primitive** — the fallback every load/store reaches
//! through [`TbaaTree::attach_load`] / [`TbaaTree::attach_store`]:
//!
//! ```text
//!   !root      = !{ !"axle_root" }
//!   !i32_leaf  = !{ !"axle_i32", !root }          (per primitive)
//!   !ptr_leaf  = !{ !"axle_ptr", !root }          (one for any pointer-shaped)
//!   !i32_tag   = !{ !i32_leaf, !i32_leaf, i64 0 }  (access tag)
//! ```
//!
//! Two loads of the same primitive share a tag; two loads of different
//! primitives observe distinct tags and LLVM may assume they don't
//! alias.
//!
//! **Path-aware struct fields** (clang's struct-path TBAA) — layered on
//! top for genuine `obj.field` accesses whose parent type and byte
//! offset are exactly known:
//!
//! ```text
//!   !struct_A  = !{ !"axle_struct.7", !i32_leaf, i64 0, !ptr_leaf, i64 8 }
//!   !field_x   = !{ !struct_A, !i32_leaf, i64 0 }   (access A.x @0)
//!   !field_y   = !{ !struct_A, !ptr_leaf, i64 8 }   (access A.y @8)
//! ```
//!
//! The struct node names its base type; a field access tag names that
//! node as its base plus the field's scalar leaf and exact offset. LLVM
//! then proves:
//!
//! * **field disjointness** — `A.x @0` and `A.y @8` sit at distinct
//!   offsets of the same struct node, so they do not alias (the win: a
//!   loop reading one field and writing another may reorder / vectorise);
//! * **containment** — the field access type is the *scalar leaf*, so a
//!   field access still may-alias a plain scalar access of the same type
//!   (a `borrow<i32>` reading the field), and a whole-struct access still
//!   aliases every field under it.
//!
//! ## Soundness invariants (a wrong tree miscompiles silently)
//!
//! A struct node is built **only** when every one of its physical fields
//! maps to a single known scalar/pointer slot
//! (`HirType::single_slot_alias_class`) *and* the
//! LLVM slot count matches the expected `header + fields (+ trailing
//! tag)` layout — the field offsets come from codegen's authoritative
//! `TargetData`, the same oracle the GEPs use, so a field tag can never
//! claim a wrong offset. If any field is an inline aggregate (static
//! array, tuple, `Range`, SIMD `Vec`, tagged `Nullable<scalar>`, inline
//! struct) the whole struct opts out and its accesses keep the flat
//! scheme. A struct / any inline aggregate whose storage overlaps its
//! own elements therefore resolves to `Unknown` (flat) or is skipped —
//! never falsely disjoined from an access to one of its fields.
//!
//! Scoped `!noalias` is an extension layered on top of this once an
//! aliasing analysis stamps the required facts.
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
