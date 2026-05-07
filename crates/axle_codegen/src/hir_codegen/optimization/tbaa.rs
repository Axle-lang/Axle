//! Type-Based Alias Analysis metadata (`!tbaa`).
//!
//! Largest single perf lever in the audit (5-10% on cache-friendly
//! workloads, audit item 3.1.1). Filled in P2.1 / P2.2:
//!
//!   - `TbaaTree`: root + leaf nodes per HIR primitive type, dedup'd
//!     via an LRU cache.
//!   - `StructTbaa`: per-struct field offset table built from
//!     `HirTypeDef::Struct` layouts.
//!   - `register_struct_layout` / `attach_load` / `attach_store`:
//!     sites of attachment in `mem/index.rs` + `mem/field.rs`.
//!
//! Scoped `!noalias` (audit 3.1.2) extends this in P2.3 once
//! `analysis::aliasing` lands (P4.3).
