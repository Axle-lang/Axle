//! Pass 5 — Ownership analysis.
//!
//! Reads the ownership qualifiers parsed on function parameters
//! (`own<T>`, `mut<T>`, `shared<T>`, default = borrowed) and records
//! them in the [`OwnershipMap`](crate::ir::OwnershipMap). Later
//! submodules will add escape analysis, storage strategy selection
//! (Stack / Arena / Heap), move checking and `new → ArenaAllocate`
//! rewriting — the full pipeline described in §8.5 of the audit.
//!
//! For now Pass 5 only lifts parameter-kind metadata into the IR so
//! subsequent passes (codegen, future move check) can reason about it
//! without re-walking the AST.

pub mod param_kinds;
pub mod move_analysis;
pub mod storage_strategy;
pub mod borrow_check;
