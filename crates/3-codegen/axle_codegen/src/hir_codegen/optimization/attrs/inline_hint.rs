//! The LLVM inlining attribute a sema-stamped [`InlineHint`] earns.
//!
//! At `-O0` LLVM's inliner is disabled, so even a one-line helper
//! (`fn add(a, b) : i32 { return a + b; }`) round-trips through a call
//! instruction. `alwaysinline` makes the inliner run on it regardless of the
//! opt level — micro-benchmarks and step-through debuggers stop seeing dozens
//! of trampoline frames for what should be a single `add`. `inlinehint` is the
//! softer form, for a short multi-statement body.
//!
//! "Is this trivial?" is sema's
//! (`axle_sema::hir_analyses::inline_decision::run`) and is stamped on
//! `HirFunction::inline_hint`. This reads the stamp and names the matching
//! attribute — no HIR-shape inspection, "codegen reads, sema decides".
//!
//! One function over an exhaustive `match`, because the three variants are one
//! decision: a fourth lands here as a compile error rather than as an arm
//! nobody wrote.

use axle_hir::{HirFunction, InlineHint};

use axle_codegen_kernel::annotate::AttrKind;

use crate::hir_codegen::read;

/// The attribute `f`'s stamped hint earns, or `None` for a body sema left to
/// the inliner's own judgement.
pub(in crate::hir_codegen) fn attr(f: &HirFunction) -> Option<AttrKind> {
    match read::function::inline_hint(f) {
        InlineHint::Always => Some(AttrKind::Alwaysinline),
        InlineHint::Hint => Some(AttrKind::Inlinehint),
        InlineHint::None => None,
        InlineHint::Never => Some(AttrKind::Noinline),
    }
}
