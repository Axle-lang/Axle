//! Function-level return type promotion + fallback terminator
//! emission.
//!
//! `effective_return_type` reads sema's pre-stamped
//! [`HirFunction::effective_return_type`]; `emit_default_return`
//! wraps a body that fell off the end with a sema-correct terminator.

use std::borrow::Cow;

use axle_hir::{HirFunction, HirType};

use crate::error::CodegenError;
use crate::hir_codegen::exit::ExitReason;
use crate::hir_codegen::ProgramCodegen;

/// LLVM-side return type for `f` — read off the HIR field populated
/// by sema's `hir_analyses::main_signature::run`.
///
/// When the field is left at its `Unit` default (test fixtures that
/// build `HirFunction` directly bypass the analysis), defer to the
/// canonical promoter on `HirFunction` so the rule lives in exactly
/// one place — "codegen reads, sema decides": the fallback below
/// **calls** the canonical promoter; it does not re-implement it.
pub(in crate::hir_codegen) fn effective_return_type(f: &HirFunction) -> Cow<'_, HirType> {
    let needs_fallback = matches!(f.effective_return_type, HirType::Unit)
        && (!matches!(f.return_type, HirType::Unit) || f.is_program_entry());
    if needs_fallback {
        // Test fixtures bypass `main_signature::run`; recompute the
        // promoted type from the signature fields alone (no whole-function
        // clone). Production HIR hits the borrow path below.
        return Cow::Owned(f.promoted_effective_return_type());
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
///   / arena rewind — those would themselves be unreachable). Sema's
///   `type_check` emits a "missing return" diagnostic so this
///   branch is unreachable in a sema-clean program; emitting
///   `unreachable` makes LLVM verify loud if one slips through.
pub(super) fn emit_default_return<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    f: &HirFunction,
    effective_ret: &HirType,
) -> Result<(), CodegenError> {
    // `void main` → `i32 main` promotion: the source declared `Unit`
    // but sema's `main_signature::run` raised the entry point's
    // effective type to `i32` so the C runtime reads a well-formed
    // exit code. `HirFunction::is_program_entry` is the sole authority
    // on which function is that entry point; the promotion itself
    // shows up as the effective type diverging from the declared one.
    let main_promoted = matches!(f.return_type, HirType::Unit)
        && f.is_program_entry()
        && f.effective_return_type != f.return_type;
    if matches!(effective_ret, HirType::Unit) || main_promoted {
        return cg.emit_function_exit(ExitReason::Return { value: None });
    }
    // `unreachable` terminator — abort path, no clean exit chain.
    cg.ir().unreachable()?;
    Ok(())
}
