//! Heuristic loop-shape detectors used to attach LLVM loop
//! metadata (`@vectorize(disable)`, unroll hints, …) when the
//! source has no explicit annotation.
//!
//! Each detector is intentionally narrow: false negatives leave
//! the source / sema-supplied hint in charge, false positives
//! cost at most a bit of code size — none affect soundness.
//!
//! Split into per-pattern submodules (audit V2 phase 2 #11):
//! * [`strided`]       — `is_strided_scatter`
//! * [`nested`]        — `contains_heavy_inner_loop`
//! * [`random_access`] — `has_non_affine_indexed_read`
//! * [`small_unroll`]  — `small_const_zero_to_n`

pub(in crate::hir_codegen) mod nested;
pub(in crate::hir_codegen) mod random_access;
pub(in crate::hir_codegen) mod small_unroll;
pub(super) mod strided;

pub(in crate::hir_codegen) use nested::contains_heavy_inner_loop;
pub(in crate::hir_codegen) use random_access::has_non_affine_indexed_read;
pub(in crate::hir_codegen) use small_unroll::small_const_zero_to_n;
pub(super) use strided::is_strided_scatter;
