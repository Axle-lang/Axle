//! Back-end-owned attribute glue over the kernel attribute mechanism.
//!
//! The mechanism of stamping an LLVM attribute lives in the L0 kernel
//! ([`axle_codegen_kernel::annotate`]), behind one door: a derivation under
//! `optimization/attrs/**` files into an
//! [`axle_codegen_kernel::annotate::FnAttrPlan`] and
//! [`axle_codegen_kernel::annotate::apply_fn_plan`] attaches it. The raw
//! per-attribute appliers are the kernel's own, so a declaration is never
//! half-attributed by a derivation that failed after the first one landed. A
//! call site is the exception the plan does not model.
//!
//! What stays on the codegen side, because the L0 kernel may not name an
//! Axle type, is the thin glue two modules here hold:
//!   - [`api::memory_effect_spec`] — maps Axle's `MemoryEffect` onto the
//!     kernel [`axle_codegen_kernel::annotate::MemoryEffectSpec`] and owns the
//!     skip-the-default policy.
//!   - [`names`] — the allocator `allockind` / `alloc-family` string
//!     attribute keys and Axle-specific family values.

pub mod api;
pub mod names;
