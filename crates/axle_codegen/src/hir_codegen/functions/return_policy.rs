//! Function-level return type promotion + fallback terminator
//! emission.
//!
//! `effective_return_type` reads sema's pre-stamped
//! [`HirFunction::effective_return_type`]; `emit_default_return`
//! wraps a body that fell off the end with a sema-correct terminator.

use crate::error::CodegenError;
use crate::hir_codegen::exit::ExitReason;
use crate::hir_codegen::ProgramCodegen;
use axle_common::abi::fn_name;
use axle_hir::{HirFunction, HirType};
use std::borrow::Cow;

/// LLVM-side return type for `f` — read off the HIR field populated
/// by sema's `analysis::main_signature::run`.
///
/// When the field is left at its `Unit` default (test fixtures that
/// build `HirFunction` directly bypass the analysis), defer to the
/// canonical promoter on `HirFunction` so the rule lives in exactly
/// one place — "codegen reads, sema decides": the fallback below
/// **calls** the canonical promoter; it does not re-implement it.
pub(in crate::hir_codegen) fn effective_return_type(f: &HirFunction) -> Cow<'_, HirType> {
    let needs_fallback = matches!(f.effective_return_type, HirType::Unit)
        && (!matches!(f.return_type, HirType::Unit) || f.name == fn_name::MAIN);
    if needs_fallback {
        // Test fixtures bypass `main_signature::run`; rebuild the
        // promoted type locally. Production HIR hits the borrow path
        // below and avoids the clone entirely.
        let mut tmp = f.clone();
        tmp.promote_main_signature();
        return Cow::Owned(tmp.effective_return_type);
    }
    Cow::Borrowed(&f.effective_return_type)
}

/// Terminate a function body that fell off the end without an
/// explicit `return`.
///
/// Policy:
/// - `Unit` return → `ret void` via the canonical exit chain.
/// - `fn main()` whose source declared `void` but was promoted to
///   `i32` → `ret 0` via the canonical exit chain (C expects main
///   to exit cleanly when it falls off the end). The zero
///   substitution lives in [`crate::hir_codegen::exit::ProgramCodegen::zero_for_promoted_return`],
///   so both shapes route through `emit_function_exit(Return { value: None })`
///   with no value-side handling here.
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
    // `void main` → `i32 main` promotion: source said `Unit` but
    // sema's `main_signature::run` raised the effective type to
    // `i32` so the C runtime sees a well-formed exit code. Detect
    // by comparing the two — no need to re-check `f.name == "main"`
    // separately past that gate.
    let main_promoted = matches!(f.return_type, HirType::Unit)
        && f.name == fn_name::MAIN
        && f.effective_return_type != f.return_type;
    if matches!(effective_ret, HirType::Unit) || main_promoted {
        return cg.emit_function_exit(ExitReason::Return { value: None });
    }
    // `unreachable` terminator — abort path, no clean exit chain.
    cg.mcg.builder.build_unreachable()?;
    Ok(())
}
