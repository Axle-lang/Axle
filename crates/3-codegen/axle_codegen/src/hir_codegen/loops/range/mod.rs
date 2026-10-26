//! `for-of` over a `HirType::Range` iterable (`lo..hi` / `lo..=hi`), the only
//! iterable shape that reaches codegen.
//!
//! Synthesises `induction = lo; while induction < hi { body; induction += 1; }`
//! with the induction carried as a header φ rather than an alloca, which is why
//! it builds its own blocks instead of riding [`super::HirLoopBuilder`]. It
//! honours the same sema-stamped loop payload, `HirLoopMeta::arena_per_iteration`
//! included. [`lower`] orchestrates; each sibling's `//!` says what it owns.

mod blocks;
mod body;
mod compare;
mod latch;
mod lower;
mod plan;

// The surface `loops::lower_for_of` builds against.
pub(in crate::hir_codegen) use lower::for_of_range;
pub(in crate::hir_codegen) use plan::RangeLoopPlan;
