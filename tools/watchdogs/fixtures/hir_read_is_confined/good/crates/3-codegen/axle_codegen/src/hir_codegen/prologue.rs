//! Fixture: the accepted lowerer shape.
//!
//! Exercises four things the gate must NOT flag:
//!
//! * a lowerer that asks `read::` for the fact instead of opening the HIR;
//! * a doc comment naming the very access it replaced — `cg.hir.uses_simd`
//!   spelled here is documentation, not an access, and a gate that cannot
//!   tell them apart makes its own rationale unwritable;
//! * a continuation line opening with `.hir_codegen` — the module path must
//!   not be mistaken for the `hir` field;
//! * an identifier ending in `hir`, which is not a field access at all.

use crate::hir_codegen::read;
use crate::hir_codegen::ProgramCodegen;

/// Whether the entry point must resolve the CPU's SIMD level first.
///
/// The fact is stamped by sema; reading it as `cg.hir.uses_simd` at the
/// lowering site is what this indirection exists to prevent.
pub(in crate::hir_codegen) fn emit_prologue(cg: &mut ProgramCodegen) {
    if read::program::needs_simd_init(cg) {
        emit_simd_init(cg);
    }
    if read::program::needs_hash_seed(cg) {
        crate::hir_codegen::builtins::emit_hash_seed_init(cg);
    }
}

/// A module path whose first segment ends in `hir` is not a field read.
pub(in crate::hir_codegen) fn route() -> Handler {
    crate::hir_codegen::stmt::dispatcher::lower
}
