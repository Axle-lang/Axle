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

/// `fn main : void` / `: inferred` is promoted to `int main()` so
/// the C runtime sees a well-formed entry point. All other
/// signatures pass through.
pub(in crate::hir_codegen) fn effective_return_type(f: &HirFunction) -> HirType {
    if f.name == fn_name::MAIN && matches!(f.return_type, HirType::Unit) {
        HirType::I32
    } else {
        f.return_type.clone()
    }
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
    let main_promoted = f.name == fn_name::MAIN && matches!(f.return_type, HirType::Unit);
    if main_promoted {
        let ty = cg.mcg.type_mapper.map(effective_ret)?;
        let zero = cg.zero_of(ty);
        return cg.emit_function_exit(ExitReason::Return { value: Some(zero) });
    }
    // `unreachable` terminator — abort path, no clean exit chain.
    cg.mcg.builder.build_unreachable()?;
    Ok(())
}
