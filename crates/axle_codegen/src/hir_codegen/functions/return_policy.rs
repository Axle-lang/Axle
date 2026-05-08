//! Function-level return type promotion + fallback terminator
//! emission.
//!
//! `effective_return_type` materialises the `void main` →
//! `i32 main` promotion the C runtime expects;
//! `emit_default_return` wraps a body that fell off the end with
//! a sema-correct terminator.

use super::super::exit::ExitReason;
use super::super::ProgramCodegen;
use crate::error::CodegenError;
use axle_common::abi::fn_name;
use axle_hir::{HirFunction, HirType};

/// LLVM-side return type for `f` — read off the HIR field populated
/// by sema's
/// [`axle_sema::hir_builder::analysis::main_signature::run`].
///
/// Falls back to `f.return_type.clone()` when the field is left at
/// its `Unit` default and the source return type is non-`Unit` — a
/// situation that only occurs in unit-test fixtures that build a
/// `HirFunction` directly without running the sema pipeline. In a
/// real compilation the analysis runs and the field is always
/// authoritative. The `void main` → `i32 main` promotion still
/// applies in either case: the analysis rewrites the field in-place
/// during a real build, and the fallback below mirrors the same
/// promotion for direct-codegen fixtures.
pub(in crate::hir_codegen) fn effective_return_type(f: &HirFunction) -> HirType {
    if matches!(f.effective_return_type, HirType::Unit) && !matches!(f.return_type, HirType::Unit) {
        return f.return_type.clone();
    }
    if f.name == fn_name::MAIN
        && matches!(f.return_type, HirType::Unit)
        && matches!(f.effective_return_type, HirType::Unit)
    {
        // Direct-codegen fixture for `main` without running the
        // analysis: emit the same `void → i32` promotion sema would.
        return HirType::I32;
    }
    f.effective_return_type.clone()
}

/// Terminate a function body that fell off the end without an
/// explicit `return`.
///
/// Policy:
/// - `Unit` return → `ret void` via the canonical exit chain.
/// - `fn main()` whose source declared `void` but was promoted to
///   `i32` → `ret 0` via the canonical exit chain (C expects main
///   to exit cleanly when it falls off the end).
/// - Any other shape → `unreachable` direct (no defers / cleanups
///   / arena_reset — those would themselves be unreachable). Sema's
///   `type_check` emits a "missing return" diagnostic so this
///   branch is unreachable in a sema-clean program; emitting
///   `unreachable` makes LLVM verify loud if one slips through.
pub(super) fn emit_default_return<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    f: &HirFunction,
    effective_ret: &HirType,
) -> Result<(), CodegenError> {
    if matches!(effective_ret, HirType::Unit) {
        return cg.emit_function_exit(ExitReason::Return { value: None });
    }
    // `void main` → `i32 main` promotion: the source said `Unit`
    // but sema's `main_signature::run` raised the effective type to
    // `i32` so the C runtime sees a well-formed exit code. Detect
    // by comparing the two — no need to re-check `f.name == "main"`.
    let main_promoted = matches!(f.return_type, HirType::Unit)
        && f.name == fn_name::MAIN
        && f.effective_return_type != f.return_type;
    if main_promoted {
        let ty = cg.mcg.type_mapper.map(effective_ret)?;
        let zero = cg.zero_of(ty);
        return cg.emit_function_exit(ExitReason::Return { value: Some(zero) });
    }
    // `unreachable` terminator — abort path, no clean exit chain.
    cg.mcg.builder.build_unreachable()?;
    Ok(())
}
